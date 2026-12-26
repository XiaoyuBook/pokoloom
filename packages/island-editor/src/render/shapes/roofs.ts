import { type BufferGeometry, Color, Vector3 } from "three";
import { type Finish, facets, sheet, slice, tube } from "../world/sculpt";
import { type Builder, CREAM, DARK, GLASS, Model, PALE, type Roofing, type Size, fixed, main } from "./model";

// 屋顶：斜面、外角、内角、平顶和屋脊，表面铺着一片片的瓦。

/** 屋檐的厚度。 */
const EAVE = 0.07;
interface Course {
  /** 瓦面鼓起的高度，`u` 从左边到右边为 -1 到 1。 */
  readonly rise: (u: number) => number;
  /** 下缘压在下一片上面的高度。 */
  readonly lap: number;
  /** 下缘往上收的长度，占一片瓦长的比例。 */
  readonly trim: (u: number) => number;
}
const arch = (u: number, wide = 1) => Math.sqrt(Math.max(0, 1 - (u / wide) ** 2));
const COURSES: Record<Exclude<Roofing, "cloth">, Course> = {
  barrel: { rise: (u) => 0.02 + 0.075 * arch(u), lap: 0.03, trim: () => 0 },
  roll: { rise: (u) => 0.02 + 0.13 * arch(u, 0.7), lap: 0.02, trim: () => 0 },
  slab: { rise: () => 0.03, lap: 0.035, trim: () => 0 },
  scale: { rise: (u) => 0.02 + 0.035 * arch(u), lap: 0.05, trim: (u) => 0.5 * (1 - arch(u)) },
};
const crest = (roofing: Exclude<Roofing, "cloth">): number =>
  COURSES[roofing].rise(0) + COURSES[roofing].lap;

/** 横向取点的位置，靠近两边的密一些，圆瓦的边才圆。 */
const ACROSS = [-1, -0.94, -0.8, -0.6, -0.32, 0, 0.32, 0.6, 0.8, 0.94, 1] as const;

/**
 * 铺满 `w × d` 的瓦，屋檐在 +z 一侧。`lift(s)` 是铺瓦的面在各处的高度，`s` 从屋檐到最里面为 0 到 1。
 * `pace` 是每格铺几片。
 */
function tiled(
  { w, d }: Pick<Size, "w" | "d">,
  lift: (s: number) => number,
  roofing: Exclude<Roofing, "cloth">,
  pace = 2,
): BufferGeometry {
  const { rise, lap, trim } = COURSES[roofing];
  const count = (length: number) => Math.min(8, Math.max(1, Math.round(length * pace)));
  const [columns, rows] = [count(w), count(d)];
  const m = new Model();
  for (let r = 0; r < rows; r++) {
    for (let c = 0; c < columns; c++) {
      const tile = sheet(ACROSS.length, 5, (i, j) => {
        const u = ACROSS[i]!;
        // 依次是：下缘的底边、下缘、中间、上缘、上缘的底边。
        const v = j < 2 ? trim(u) : j === 2 ? 0.6 : 1;
        const s = (r + v) / rows;
        const raised = j === 0 || j === 4 || Math.abs(u) === 1 ? 0 : rise(u) + lap * (1 - v);
        return new Vector3(((c + (u + 1) / 2) / columns - 0.5) * w, lift(s) + raised, (0.5 - s) * d);
      });
      const tone = (c + r) % 2 ? 0.95 : 1.07;
      m.add(tile, {
        ...main(tone, "plain", 0.6),
        // 凹凸瓦之间的水槽颜色浅一些。
        color: (at) => {
          const u = Math.abs((((at.x / w + 0.5) * columns) % 1) * 2 - 1);
          return new Color().setScalar(tone + (roofing === "roll" && u > 0.7 ? 0.35 : 0));
        },
      });
    }
  }
  return m.build();
}

/** 顶面四个角高低不同的实心块。高度依次为左后、右后、右前、左前，顶面沿左后到右前折开。 */
function lean(
  { w, d }: Pick<Size, "w" | "d">,
  tops: readonly [number, number, number, number],
  thick?: number,
): BufferGeometry {
  const spots = [[-1, -1], [1, -1], [1, 1], [-1, 1]] as const;
  const at = (i: number, y: number) => new Vector3((spots[i]![0] * w) / 2, y, (spots[i]![1] * d) / 2);
  const top = tops.map((y, i) => at(i, y)) as [Vector3, Vector3, Vector3, Vector3];
  const base = tops.map((y, i) => at(i, thick === undefined ? 0 : y - thick)) as typeof top;
  const wall = (a: number, b: number) => [base[a]!, base[b]!, top[b]!, top[a]!];
  const solid = thick === undefined;
  // 最低的一边是屋檐，其余是山墙。
  const eave = (a: number, b: number) => tops[a] === tops[b] && tops[a] === Math.min(...tops);
  const m = new Model().add(facets([[top[0], top[3], top[2]], [top[0], top[2], top[1]]]), main(solid ? 0.8 : 1.04));
  for (const [a, b] of [[3, 2], [2, 1], [1, 0], [0, 3]] as const) {
    m.add(facets([wall(a, b)]), !solid || eave(a, b) ? main(0.74) : PALE);
  }
  return m.add(facets([[base[0], base[1], base[2]], [base[0], base[2], base[3]]]), solid ? PALE : main(0.86)).build();
}

const TOPS = {
  slope: [1, 1, 0, 0],
  /** 外角：只有左后一角高，两面都往下斜。 */
  hip: [1, 0, 0, 0],
  /** 内角：只有右前一角低，两面屋顶在这里交会。 */
  valley: [1, 1, 0, 1],
} as const;

/** 往后上方抬起的屋面，前低后高。外角和内角还往左抬。 */
function roof(size: Size, roofing: Roofing = "barrel", kind: keyof typeof TOPS = "slope"): BufferGeometry {
  const { w, h, d } = size;
  if (roofing === "cloth") {
    const thick = 0.045;
    return lean(size, TOPS[kind].map((k) => thick + k * (h - thick)) as [number, number, number, number], thick);
  }
  const high = h - crest(roofing);
  const lift = (s: number) => EAVE + s * (high - EAVE);
  const m = new Model().add(lean(size, TOPS[kind].map(lift) as [number, number, number, number]));
  const front = tiled(size, lift, roofing);
  if (kind === "slope") return m.add(front).build();
  // 两面各铺满一整格，再沿对角线切掉多余的一半。
  const side = tiled({ w: d, d: w }, lift, roofing).rotateY(Math.PI / 2);
  const cut = new Vector3(d, 0, -w).normalize().multiplyScalar(kind === "hip" ? -1 : 1);
  m.add(slice(front, cut)).add(slice(side, cut.clone().negate()));
  if (kind === "hip") {
    const r = Math.min(0.1, Math.min(w, d) * 0.1);
    const top = new Vector3(-w / 2 + r, h - r, -d / 2 + r);
    m.add(tube([top, new Vector3(w / 2 - r * 1.4, r, d / 2 - r * 1.4)], [r, r], 10), main(0.9));
  }
  return m.build();
}

/** 架在四面墙上的人字顶，屋脊左右走向，前后各铺一面瓦。`y` 是墙头的高度。 */
export function gable(size: Size, y: number, wall: Finish, roofing: Exclude<Roofing, "cloth"> = "barrel"): BufferGeometry {
  const { w, h, d } = size;
  const high = h - crest(roofing);
  const lift = (s: number) => y + EAVE + s * (high - y - EAVE);
  const m = new Model();
  const v = (x: number, up: number, z: number) => new Vector3((x * w) / 2, up, (z * d) / 2);
  for (const x of [-0.86, 0.86]) {
    const ends = [v(x, y, 1), v(x, y, -1), v(x, high - 0.02, 0)];
    m.add(facets([x > 0 ? ends : ends.toReversed()]), wall);
  }
  // 屋面有厚度，从檐下看也是实的。
  const under = [v(-1, y, 1), v(1, y, 1), v(1, high - EAVE, 0), v(-1, high - EAVE, 0), v(-1, y, -1), v(1, y, -1)] as const;
  const over = [v(-1, y + EAVE, 1), v(1, y + EAVE, 1), v(1, high, 0), v(-1, high, 0), v(-1, y + EAVE, -1), v(1, y + EAVE, -1)] as const;
  const trim = main(0.74);
  m.add(facets([[under[3], under[2], under[1], under[0]], [under[5], under[2], under[3], under[4]]]), main(0.7));
  m.add(facets([[under[0], under[1], over[1], over[0]], [under[5], under[4], over[4], over[5]]]), trim);
  m.add(facets([
    [under[1], under[2], over[2], over[1]], [under[2], under[5], over[5], over[2]],
    [under[3], under[0], over[0], over[3]], [under[4], under[3], over[3], over[4]],
  ]), trim);
  const pace = Math.min(1.5, 7 / Math.max(w, d));
  const slope = tiled({ w, d: d / 2 }, lift, roofing, pace);
  m.add(slope.clone().translate(0, 0, d / 4)).add(slope.rotateY(Math.PI).translate(0, 0, -d / 4));
  const r = 0.1;
  return m.rod([-w / 2, h - r, 0], [w / 2, h - r, 0], r, main(0.92), 10).build();
}

/** 沿左右方向的拱，`bands` 是凸起的几道箍的位置。 */
function vault({ w, d }: Size, base: number, tall: number, half: number, bands: readonly number[]): Model {
  const wide = 0.055;
  const xs = [
    ...new Set([-w / 2, w / 2, ...bands.flatMap((x) => [x - wide, x + wide].map((v) => Math.min(w / 2, Math.max(-w / 2, v))))]),
  ].toSorted((a, b) => a - b);
  const m = new Model();
  const turns = 15;
  const point = (x: number, j: number, r: number) => {
    const a = (j / (turns - 1)) * Math.PI;
    return new Vector3(x, base + Math.sin(a) * (tall - 0.03 + r), Math.cos(a) * Math.min(d / 2, half + r));
  };
  for (let i = 1; i < xs.length; i++) {
    const [from, to] = [xs[i - 1]!, xs[i]!];
    const raised = bands.some((x) => Math.abs((from + to) / 2 - x) < wide);
    const r = raised ? 0.03 : 0;
    m.add(sheet(2, turns, (k, j) => point(k ? to : from, j, r)), main(raised ? 0.88 : 1.02));
    if (!raised) continue;
    for (const [x, out] of [[from, -1], [to, 1]] as const) {
      const rim = Array.from({ length: turns }, (_, j) => [point(x, j, 0), point(x, j, r)] as const);
      const ring = rim.slice(1).map((b, j) => {
        const a = rim[j]!;
        const face = [a[0], a[1], b[1], b[0]];
        return out > 0 ? face.toReversed() : face;
      });
      m.add(facets(ring), main(0.8));
    }
  }
  for (const side of [-1, 1]) {
    const rim = Array.from({ length: turns }, (_, j) => point((side * w) / 2, j, 0));
    const floor = [new Vector3((side * w) / 2, base, -half), new Vector3((side * w) / 2, base, half)];
    const cap = [...floor, ...rim.slice(1, -1)];
    m.add(facets([side > 0 ? [cap[1]!, cap[0]!, ...rim.slice(1, -1).toReversed()] : [cap[0]!, cap[1]!, ...rim.slice(1, -1)]]), PALE);
  }
  return m;
}

export const ROOFS = {
  slope: (size, _, roofing) => roof(size, roofing),
  hip: (size, _, roofing) => roof(size, roofing, "hip"),
  valley: (size, _, roofing) => roof(size, roofing, "valley"),
  /** 平铺的屋面，铺在这一格的底部，与下面斜面的高处接上。 */
  flatRoof(size, _, roofing = "barrel") {
    if (roofing === "cloth") return lean(size, [0.045, 0.045, 0.045, 0.045], 0.045);
    const thick = Math.min(size.h, 1) * 0.16;
    return new Model()
      .add(lean(size, [thick, thick, thick, thick]))
      .add(tiled(size, () => thick, roofing))
      .build();
  },
  /** 屋面上开的小窗，带一个小山墙。 */
  dormer(size, _, roofing) {
    const { w, h, d } = size;
    const m = new Model().add(roof(size, roofing));
    const v = (x: number, y: number, z: number) => new Vector3(x * w, y * h, z * d);
    const [wide, low, top] = [0.36, 0.05, 0.72];
    const [near, far] = [0.47, -0.2];
    const ridge = [v(0, top, near), v(0, top, far)] as const;
    m.add(facets([
      [v(wide, low, near), v(wide, low, 0.4), ridge[1], ridge[0]],
      [v(-wide, low, 0.4), v(-wide, low, near), ridge[0], ridge[1]],
    ]), main(1.08));
    m.add(facets([[v(-wide, low, near), v(wide, low, near), v(0, top, near)]]), main(0.82));
    m.add(facets([[v(-wide * 0.7, low, near + 0.008), v(wide * 0.7, low, near + 0.008), v(0, top - 0.17, near + 0.008)]]), CREAM);
    m.add(facets([[v(-wide * 0.38, low, near + 0.016), v(wide * 0.38, low, near + 0.016), v(0, top - 0.34, near + 0.016)]]), fixed("#8f8696"));
    return m.build();
  },
  /** 斜着的天窗。 */
  skylight(size) {
    const { w, h, d } = size;
    const y = (s: number) => 0.12 + s * (h - 0.2);
    const m = new Model().add(lean(size, [y(1), y(1), y(0), y(0)]));
    const at = (x: number, s: number, up: number) => new Vector3(x * w, y(s) + up, (0.5 - s) * d);
    m.add(facets([[at(-0.38, 0.12, 0.012), at(0.38, 0.12, 0.012), at(0.38, 0.88, 0.012), at(-0.38, 0.88, 0.012)]]), GLASS);
    for (const [a, b] of [
      [at(-0.42, 0.06, 0.02), at(-0.42, 0.94, 0.02)], [at(0.42, 0.06, 0.02), at(0.42, 0.94, 0.02)],
      [at(-0.42, 0.06, 0.02), at(0.42, 0.06, 0.02)], [at(-0.42, 0.94, 0.02), at(0.42, 0.94, 0.02)],
      [at(0, 0.06, 0.02), at(0, 0.94, 0.02)],
    ] as const) m.add(tube([a, b], [0.05, 0.05], 8), main(1.04));
    return m.build();
  },
  /** 盖在屋脊上的半圆，左右走向。 */
  ridge(size) {
    const { w, h, d } = size;
    const [base, tall] = [0.14, Math.min(h - 0.17, d * 0.52)];
    const half = d * 0.46;
    const ends = [-w / 2, ...Array.from({ length: Math.max(1, Math.round(w)) }, (_, i) => ((i + 0.5) / Math.max(1, Math.round(w)) - 0.5) * w), w / 2];
    return vault(size, base, tall, half, ends)
      .box([w, base, half * 2], [0, 0, 0], main(0.8), 0.02)
      .build();
  },
  /** 装在墙上的遮阳棚，两色相间，前缘往下垂。 */
  awning({ w, h, d }) {
    const m = new Model();
    const stripes = 2 * Math.min(12, Math.max(1, Math.round(w)));
    const steps = 8;
    for (let k = 0; k < stripes; k++) {
      const cloth = sheet(ACROSS.length, steps, (i, j) => {
        const u = ACROSS[i]!;
        // 从前缘往墙上走：先陡后缓。
        const t = j / (steps - 1);
        const a = (1 - t) * (Math.PI / 2);
        const [round, straight] = [Math.cos(a), t];
        const y = 0.12 + (h - 0.22) * (round * 0.55 + straight * 0.45);
        const hem = j === 0 ? 0.12 * arch(u) : 0;
        const z = d / 2 - 0.03 - (d - 0.05) * (1 - Math.sin(a) * 0.55 - (1 - t) * 0.45);
        return new Vector3(((k + (u + 1) / 2) / stripes - 0.5) * w, y - hem + 0.08 * arch(u) * Math.min(1, t * 3), z);
      }, true);
      m.add(cloth, k % 2 ? main(1.04, "weave", 0.4) : CREAM);
    }
    return m.box([w - 0.04, 0.07, 0.07], [0, h - 0.13, -d / 2 + 0.05], DARK, 0.02).build();
  },
} satisfies Record<string, Builder>;
