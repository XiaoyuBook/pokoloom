import { type BufferGeometry, Color, Vector3 } from "three";
import type { DecorKind } from "../../core";
import { blade, combine, disc, finish, lump, mixed, tube } from "./sculpt";

// 草木石头的形状，全部由代码生成。以底部中心为原点，单位为格。

const v = (x: number, y: number, z: number) => new Vector3(x, y, z);

/** 叶子的颜色。`tint` 是随每株自己的颜色变化的程度。 */
interface Leaves {
  readonly low: string;
  readonly high: string;
  readonly tint: number;
  /** 花随哪种颜色变化，含义同 `Finish.tint`。默认随每株自己的颜色。 */
  readonly bloom?: number;
}
/** 只有明暗，颜色全由每一株自己决定。 */
export const PLAIN_LEAVES: Leaves = { low: "#9c9c9c", high: "#ffffff", tint: 1, bloom: -1 };

/** 叶团的颜色：上亮下暗，鼓起处亮，凹处暗。 */
function foliage(low: string, high: string, rise: (at: Vector3) => number, bottom: number, top: number) {
  const tone = mixed(low, high);
  return (at: Vector3, normal: Vector3) =>
    tone(((at.y - bottom) / (top - bottom)) * 0.5 + rise(at) * 0.34 + normal.y * 0.24 - 0.02);
}

/** 头一种树的树冠，果子要挂在它的表面。 */
export const CROWN = { radius: 1.72, at: 2.62, squash: 0.9 } as const;

function roundTree(style: number, leaves: Leaves = { low: "#3f9a35", high: "#b2e35c", tint: 1 }): BufferGeometry {
  const { radius, at: middle, squash } = [
    CROWN,
    { radius: 1.52, at: 2.85, squash: 1.02 },
    { radius: 1.85, at: 2.5, squash: 0.82 },
  ][style]!;
  const { geometry, rise } = lump({
    radius,
    detail: 5,
    bumps: [36, 30, 42][style]!,
    relief: 0.14,
    seed: style * 3 + 1,
    squash,
  });
  const color = foliage(leaves.low, leaves.high, rise, -radius, radius);
  const crown = finish(geometry, { color, tint: leaves.tint, tile: "leaf", grain: 0.85, sway: 0.6 });
  crown.translate(0, middle, 0);
  const bark = mixed("#8a5a33", "#b98452");
  const wood = { color: (at: Vector3) => bark(at.y / 1.4), tile: "plank", grain: 0.3 } as const;
  const trunk = finish(
    tube(
      [v(0, -0.1, 0), v(0.02, 0.28, 0), v(-0.03, 0.9, 0.02), v(0.02, 1.7, 0)],
      [0.54, 0.37, 0.31, 0.34],
      10,
    ),
    wood,
  );
  // 树根往四周张开，扎进地里。
  const roots = Array.from({ length: 5 }, (_, i) => {
    const a = i * 1.2566 + 0.5 + style;
    const [x, z] = [Math.cos(a), Math.sin(a)];
    const out = 0.7 + (i % 2) * 0.1;
    return finish(
      tube([v(x * 0.2, 0.36, z * 0.2), v(x * 0.48, 0.13, z * 0.48), v(x * out, -0.06, z * out)], [0.18, 0.13, 0.05], 5),
      wood,
    );
  });
  return combine([trunk, ...roots, crown]);
}

function palm(style: number, leaves: Leaves = { low: "#3d9a45", high: "#a6de5b", tint: 0.7 }): BufferGeometry {
  const height = [4.1, 3.4][style]!;
  const lean = [0.8, -0.55][style]!;
  const spine = (t: number) => v(lean * t * t, height * t, lean * 0.3 * Math.sin(t * 3));
  const joints = 8;
  const bark = mixed("#a87a48", "#d8b27a");
  const trunk = finish(
    tube(
      Array.from({ length: joints * 2 }, (_, i) => spine(((i >> 1) + (i % 2) * 0.86) / joints)),
      Array.from({ length: joints * 2 }, (_, i) => 0.36 - (i / joints / 2) * 0.17 + (i % 2) * 0.045),
      9,
    ),
    { color: (at) => bark((at.y * 1.9) % 1) },
  );
  const top = spine(1);
  const parts = [trunk];
  const leaf = mixed(leaves.low, leaves.high);
  // 下层长而下垂，上层短而扬起，树冠才饱满。
  for (const [count, reach, up, droop] of [
    [9, 2.1, 0.5, 1.5],
    [6, 1.45, 0.95, 0.75],
  ] as const) {
    for (let i = 0; i < count; i++) {
      const a = (i / count) * Math.PI * 2 + style + reach;
      const [dx, dz] = [Math.cos(a), Math.sin(a)];
      const length = reach + (i % 3) * 0.16;
      const g = blade({
        bend: (t) =>
          v(top.x + dx * length * t, top.y + 0.06 + Math.sin(t * 2.1) * up - t * t * droop, top.z + dz * length * t),
        width: (t) => 1.08 * Math.sin(Math.min(1, t * 0.98 + 0.1) * Math.PI) ** 0.7 + 0.04,
        across: v(-dz, 0, dx),
        steps: 7,
        fold: 0.5,
        lift: 0.35,
      });
      parts.push(
        finish(g, {
          color: (at) =>
            leaf(0.86 - Math.hypot(at.x - top.x, at.z - top.z) / 3 + (i % 2) * 0.14 + (up > 0.6 ? 0.18 : 0)),
          tint: leaves.tint,
          tile: "leaf",
          grain: 0.3,
          sway: 1,
        }),
      );
    }
  }
  for (let i = 0; i < 3; i++) {
    const a = i * 2.1 + style;
    const nut = lump({ radius: 0.21, detail: 2, bumps: 6, relief: 0.04, seed: i }).geometry;
    nut.translate(top.x + Math.cos(a) * 0.3, top.y - 0.2, top.z + Math.sin(a) * 0.3);
    parts.push(finish(nut, { color: "#8a5b35" }));
  }
  return combine(parts);
}

function bush(style: number, leaves: Leaves = { low: "#3c9440", high: "#a5dc58", tint: 0 }): BufferGeometry {
  const parts: BufferGeometry[] = [];
  const balls = [
    [0, 0.36, 0, 0.46],
    [0.3, 0.27, 0.12, 0.33],
    [-0.28, 0.28, 0.1, 0.35],
    [0.03, 0.26, -0.28, 0.32],
  ] as const;
  balls.forEach(([x, y, z, radius], i) => {
    const { geometry, rise } = lump({ radius, detail: 2, bumps: 12, relief: 0.13, seed: i + style, squash: 0.94 });
    const color = foliage(leaves.low, leaves.high, rise, -radius, radius);
    const how = { color, tint: leaves.tint, tile: "leaf", grain: 0.8, sway: 0.25 } as const;
    parts.push(finish(geometry, how).translate(x, y, z));
  });
  // 有的灌木开花，花色由每一丛自己的颜色决定。
  if (style > 0) {
    for (let i = 0; i < 11; i++) {
      const y = 0.95 - (i / 11) * 0.75;
      const a = i * 2.4 + style;
      const r = Math.sqrt(1 - y * y) * 0.52;
      const bloom = lump({ radius: 0.09, detail: 0, bumps: 1, relief: 0, seed: i }).geometry;
      bloom.translate(Math.cos(a) * r, 0.33 + y * 0.46, Math.sin(a) * r);
      parts.push(finish(bloom, { color: "#ffffff", tint: leaves.bloom ?? 1, sway: 0.25 }));
    }
  }
  return combine(parts);
}

function flower(style: number): BufferGeometry {
  const parts: BufferGeometry[] = [];
  const stems = [
    [0, 0, 0.52, 1],
    [0.22, 0.16, 0.4, 0.86],
    [-0.2, 0.12, 0.44, 0.9],
    [0.06, -0.22, 0.36, 0.8],
  ] as const;
  for (const [x, z, height, size] of stems.slice(0, style === 0 ? 4 : 3)) {
    parts.push(
      finish(tube([v(x, 0, z), v(x * 1.08, height, z * 1.08)], [0.02, 0.016], 4), { color: "#6fae3e", sway: 1 }),
    );
    const [fx, fz] = [x * 1.08, z * 1.08];
    if (style === 0) {
      // 五瓣小花。
      for (let i = 0; i < 5; i++) {
        const a = (i / 5) * Math.PI * 2 + x * 9;
        const [dx, dz] = [Math.cos(a) * size, Math.sin(a) * size];
        const petal = blade({
          bend: (t) => v(fx + dx * 0.19 * t, height + 0.05 * Math.sin(t * 2.6), fz + dz * 0.19 * t),
          width: (t) => 0.15 * size * Math.sin(Math.min(1, t * 0.85 + 0.15) * Math.PI) ** 0.6,
          across: v(-dz / size, 0, dx / size),
          steps: 2,
          lift: 0.5,
        });
        parts.push(finish(petal, { color: "#ffffff", tint: 1, sway: 1 }));
      }
      const heart = lump({ radius: 0.062 * size, detail: 0, bumps: 1, relief: 0, seed: 0, squash: 0.8 }).geometry;
      parts.push(finish(heart.translate(fx, height + 0.03, fz), { color: "#ffd24a", sway: 1 }));
    } else {
      // 郁金香：杯状花头。
      const cup = lump({ radius: 0.12 * size, detail: 1, bumps: 5, relief: 0.24, seed: 2, squash: 1.24 }).geometry;
      parts.push(finish(cup.translate(fx, height + 0.08, fz), { color: "#ffffff", tint: 1, sway: 1 }));
    }
    const leaf = blade({
      bend: (t) => v(fx + t * 0.16 * (x >= 0 ? 1 : -1), Math.sin(t * 2) * 0.24, fz + t * 0.05),
      width: (t) => 0.09 * Math.sin(Math.min(1, t + 0.15) * Math.PI) + 0.01,
      across: v(0, 0, 1),
      steps: 3,
    });
    parts.push(finish(leaf, { color: "#7cc04a", sway: 0.6 }));
  }
  return combine(parts);
}

function tuft(style: number, leaves: Leaves = { low: "#56a02e", high: "#d6f078", tint: 0.6 }): BufferGeometry {
  const tone = mixed(leaves.low, leaves.high);
  // 一丛尖叶往四周散开：里面几片高而直，外面一圈矮一些、往外倒；根上颜色深，叶尖发亮。
  const parts = Array.from({ length: 11 }, (_, i) => {
    const a = i * 2.39996 + style * 1.3;
    const inner = i % 3 === 0;
    const out = inner ? 0.1 : 0.3 + (i % 4) * 0.045;
    const height = inner ? 0.8 - (i % 2) * 0.1 : 0.58 - (i % 4) * 0.06;
    const [dx, dz] = [Math.cos(a), Math.sin(a)];
    const g = blade({
      bend: (t) => v(dx * (0.04 + out * t * t), height * Math.sin(t * 1.5), dz * (0.04 + out * t * t)),
      width: (t) => 0.17 * Math.sin(Math.min(1, t * 0.8 + 0.2) * Math.PI) ** 0.8 * (1 - t * 0.55) + 0.004,
      across: v(-dz, 0, dx),
      steps: 3,
      lift: 0.75,
    });
    return finish(g, { color: (at) => tone(Math.max(0, at.y / height) ** 1.4), tint: leaves.tint, sway: 1 });
  });
  return combine(parts);
}

function rock(style: number): BufferGeometry {
  const stone = mixed("#9b8d80", "#d8cdbd");
  const moss = new Color("#a9c95a");
  const { geometry, rise } = lump({
    radius: 0.5,
    detail: 4,
    bumps: [7, 9][style]!,
    relief: 0.34,
    seed: style * 5 + 2,
    squash: [0.72, 0.9][style]!,
  });
  geometry.translate(0, 0.22, 0);
  return finish(geometry, {
    color: (at, normal) => {
      const c = stone(normal.y * 0.4 + 0.42 + rise(at.clone().setY(at.y - 0.22)) * 0.2);
      return normal.y > 0.78 && style === 0 ? c.lerp(moss, 0.7) : c;
    },
  });
}

function lily(style: number): BufferGeometry {
  const pad = finish(disc(0.4, 0.05, 18).translate(0, -0.2, 0), {
    color: (at, normal) => mixed("#3f9b4a", "#86cf5c")(normal.y * 0.6 + 0.4 - Math.hypot(at.x, at.z) * 0.3),
  });
  if (style === 0) return pad;
  const petals = Array.from({ length: 7 }, (_, i) => {
    const a = (i / 7) * Math.PI * 2;
    const [dx, dz] = [Math.cos(a), Math.sin(a)];
    const g = blade({
      bend: (t) => v(dx * 0.2 * t, -0.16 + 0.2 * Math.sin(t * 1.5), dz * 0.2 * t),
      width: (t) => 0.13 * Math.sin(Math.min(1, t * 0.8 + 0.2) * Math.PI) + 0.01,
      across: v(-dz, 0, dx),
      steps: 3,
    });
    return finish(g, { color: "#ffffff", tint: 1 });
  });
  return combine([pad, ...petals]);
}

function reed(style: number): BufferGeometry {
  const tone = mixed("#6f9d3e", "#b9d766");
  const parts = Array.from({ length: 5 }, (_, i) => {
    const a = i * 2.2 + style;
    const [dx, dz] = [Math.cos(a), Math.sin(a)];
    const height = 0.95 - (i % 3) * 0.16;
    const g = blade({
      bend: (t) => v(dx * (0.1 + 0.2 * t * t), -0.6 + (height + 0.6) * t, dz * (0.1 + 0.2 * t * t)),
      width: (t) => 0.085 * (1 - t) ** 0.6 + 0.006,
      across: v(-dz, 0, dx),
      steps: 4,
      lift: 0.6,
    });
    return finish(g, { color: (at) => tone(at.y), sway: 1 });
  });
  for (const [x, z, height] of [
    [0.06, 0.02, 1.05],
    [-0.1, 0.1, 0.86],
  ] as const) {
    parts.push(
      finish(tube([v(x, -0.6, z), v(x, height, z)], [0.016, 0.014], 4), { color: "#8fae4c", sway: 1 }),
      finish(
        tube([v(x, height - 0.3, z), v(x, height - 0.26, z), v(x, height - 0.05, z), v(x, height, z)], [0.02, 0.058, 0.058, 0.02], 6),
        { color: "#9a6a3c", sway: 1 },
      ),
    );
  }
  return combine(parts);
}

interface Kind {
  readonly styles: number;
  readonly build: (style: number, leaves?: Leaves) => BufferGeometry;
  /** 每株自己的颜色，从中按编号挑一种。 */
  readonly tints: readonly string[];
  readonly shadow: boolean;
  /** 占的范围：四周各几格、多高。规划物件进入这个范围时不再显示。 */
  readonly reach: number;
  readonly tall: number;
}

export const DECOR: Record<DecorKind, Kind> = {
  tree: {
    styles: 3,
    build: roundTree,
    tints: ["#ffffff", "#f1ffd8", "#e6f7e0", "#fff6cf"],
    shadow: true,
    reach: 1,
    tall: 4,
  },
  palm: { styles: 2, build: palm, tints: ["#ffffff", "#f4ffdc"], shadow: true, reach: 0, tall: 4 },
  bush: {
    styles: 2,
    build: bush,
    tints: ["#ff9ec4", "#fff1a8", "#ffffff", "#ff7d72", "#c9a7f5"],
    shadow: true,
    reach: 0,
    tall: 1,
  },
  flower: {
    styles: 2,
    build: flower,
    tints: ["#ffffff", "#ffb3d1", "#ffd95e", "#ff8a7a", "#b9a5ff", "#8fc6ff"],
    shadow: false,
    reach: 0,
    tall: 1,
  },
  tuft: { styles: 2, build: tuft, tints: ["#ffffff", "#f6ffd0"], shadow: false, reach: 0, tall: 1 },
  rock: { styles: 2, build: rock, tints: ["#ffffff"], shadow: true, reach: 0, tall: 1 },
  lily: { styles: 2, build: lily, tints: ["#ffc4dc", "#ffffff"], shadow: false, reach: 0, tall: 0 },
  reed: { styles: 2, build: reed, tints: ["#ffffff"], shadow: false, reach: 0, tall: 1 },
};
