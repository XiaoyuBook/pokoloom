import { BoxGeometry, type BufferGeometry, Color, Vector3 } from "three";
import type { Vec3 } from "../../core";
import { blade, combine, finish, lump, mixed, tube } from "./sculpt";

/** 随主色变化的部分只写明暗。 */
const grey = (shade: number) => `#${new Color().setScalar(shade).getHexString()}`;
const v = (x: number, y: number, z: number) => new Vector3(x, y, z);
type Triple = [number, number, number];

export function plank(size: Triple, at: Triple, color: string, lean = 0): BufferGeometry {
  return finish(new BoxGeometry(...size).rotateY(lean).translate(...at), { color, tile: "plank", grain: 0.5 });
}
function stone(points: Vector3[], radii: number[]): BufferGeometry {
  return finish(tube(points, radii, 8), { color: "#e9e4d6", tile: "stone", grain: 0.3 });
}

/** 栅栏的一根立柱，和连到东边一格的横杆。立柱在格子中央。 */
export const FENCES: Record<string, { post: () => BufferGeometry; rail: () => BufferGeometry }> = {
  fence: {
    post: () =>
      combine([
        plank([0.24, 0.62, 0.24], [0, 0.31, 0], "#c48a5a"),
        plank([0.31, 0.2, 0.31], [0, 0.72, 0], "#e0a673"),
      ]),
    rail: () =>
      combine([
        plank([1, 0.12, 0.1], [0.5, 0.56, 0], "#d2965f"),
        plank([1, 0.12, 0.1], [0.5, 0.29, 0], "#c48a5a"),
      ]),
  },
  "stone-fence": {
    post: () => combine([stone([v(0, 0, 0), v(0, 0.76, 0), v(0, 0.86, 0)], [0.17, 0.16, 0.08])]),
    rail: () => combine([stone([v(0, 0.6, 0), v(1, 0.6, 0)], [0.09, 0.09])]),
  },
  "metal-fence": {
    post: () => combine([metal([0.12, 0.9, 0.12], [0, 0.45, 0], 0.8)]),
    rail: () =>
      combine([
        metal([1, 0.07, 0.07], [0.5, 0.82, 0], 1),
        metal([1, 0.05, 0.05], [0.5, 0.48, 0], 0.9),
        metal([1, 0.05, 0.05], [0.5, 0.16, 0], 0.8),
      ]),
  },
};

/** 灰底的一根金属件，染成物件自己的主色。 */
function metal(size: Triple, at: Triple, shade: number): BufferGeometry {
  return finish(new BoxGeometry(...size).translate(...at), { color: grey(shade), tint: 1 });
}

/** 光秃秃的枯树：粗树干，底下张开的根，顶上几根朝天的短枝。 */
function bareTree(): BufferGeometry {
  const bark = mixed("#a48b79", "#d3bfac");
  const how = { color: (at: Vector3) => bark(at.y / 2.6), tile: "plank", grain: 0.35 } as const;
  const parts = [
    tube([v(0, -0.05, 0), v(0.01, 0.22, 0), v(0.03, 0.8, 0), v(0, 1.45, 0.02)], [0.58, 0.4, 0.33, 0.36], 7),
    tube([v(-0.12, 1.25, 0), v(-0.36, 1.75, 0.04), v(-0.4, 2.25, 0.08), v(-0.3, 2.62, 0.06)], [0.25, 0.2, 0.13, 0.03], 5),
    tube([v(0.1, 1.25, 0.04), v(0.22, 1.8, 0.1), v(0.16, 2.35, 0.14), v(0.24, 2.85, 0.1)], [0.24, 0.19, 0.12, 0.03], 5),
    tube([v(0.14, 1.2, -0.06), v(0.52, 1.5, -0.16), v(0.82, 1.92, -0.2), v(0.9, 2.3, -0.16)], [0.21, 0.16, 0.1, 0.03], 5),
  ];
  for (let i = 0; i < 5; i++) {
    const a = i * 1.2566 + 0.4;
    const [x, z] = [Math.cos(a), Math.sin(a)];
    parts.push(tube([v(x * 0.25, 0.26, z * 0.25), v(x * 0.52, 0.1, z * 0.52), v(x * 0.76, -0.04, z * 0.76)], [0.17, 0.13, 0.04], 4));
  }
  return combine(parts.map((g) => finish(g, how)));
}

/** 木楼梯：四块踏板搭在两边的斜梁上，底下是空的。正面朝 +z，往 -z 上一级。 */
function woodStairs(): BufferGeometry {
  const parts = [0, 1, 2, 3].map((i) =>
    plank([0.98, 0.11, 0.3], [0, 0.195 + i * 0.25, 0.35 - i * 0.235], i % 2 ? "#d79c60" : "#e0a86c"),
  );
  for (const x of [-0.38, 0.38]) {
    const beam = new BoxGeometry(0.12, 0.14, 1.12).rotateX(Math.PI / 4).translate(x, 0.42, 0);
    parts.push(finish(beam, { color: "#b57c48", tile: "plank", grain: 0.4 }));
    parts.push(plank([0.14, 0.72, 0.14], [x, 0.36, -0.4], "#b57c48"));
  }
  return combine(parts);
}

/** 石楼梯：实心的四级，朝向与木楼梯相同。 */
function stoneStairs(): BufferGeometry {
  return combine(
    [0, 1, 2, 3].map((i) => {
      const depth = 1 - i * 0.25;
      const g = new BoxGeometry(1, 0.25, depth).translate(0, 0.125 + i * 0.25, (depth - 1) / 2);
      return finish(g, { color: i % 2 ? "#c3c3cc" : "#cfcfd8", tile: "brick", grain: 0.4 });
    }),
  );
}

/** 干高草：一圈往外翻的宽叶，中间几片短的带点紫。 */
function dryGrass(): BufferGeometry {
  const leaf = (i: number, inner: boolean) => {
    const a = i * 2.39996;
    const [dx, dz] = [Math.cos(a), Math.sin(a)];
    const [out, height] = inner ? [0.12, 0.38] : [0.36 + (i % 3) * 0.07, 0.58 - (i % 3) * 0.11];
    const tone = inner ? mixed("#6b4c5c", "#94708c") : mixed("#8c6a4c", "#d0a97e");
    const g = blade({
      bend: (t) => v(dx * (0.04 + out * t), height * Math.sin(t * 1.9), dz * (0.04 + out * t)),
      width: (t) => (inner ? 0.12 : 0.3) * Math.sin(0.5 + t * 2.6),
      across: v(-dz, 0, dx),
      // 全岛有几百丛，面数要省。
      steps: 2,
      lift: 0.7,
    });
    return finish(g, { color: (at) => tone(at.y / height), sway: 0.7 });
  };
  return combine(Array.from({ length: 10 }, (_, i) => leaf(i, i >= 8)));
}

/** 从 (x, y, z) 往外伸的一片尖叶或花瓣。 */
function petal(at: Triple, angle: number, long: number, rise: number, wide: number, color: string, sway = 0.5, tint = 0) {
  const [dx, dz] = [Math.cos(angle), Math.sin(angle)];
  const g = blade({
    bend: (t) => v(at[0] + dx * long * t, at[1] + rise * t, at[2] + dz * long * t),
    width: (t) => wide * (0.35 + 1.3 * t * (1 - t) * 2),
    across: v(-dz, 0, dx),
    steps: 1,
    lift: 0.6,
  });
  return finish(g, { color, sway, tint });
}

/** 干野花：一小丛黄绿的叶，上面几朵灰褐色的花头。 */
function dryFlower(): BufferGeometry {
  const parts = [0, 1, 2, 3, 4].map((i) => petal([0, 0.02, 0], i * 1.257, 0.42, 0.24, 0.24, i % 2 ? "#a8b25a" : "#8f9c4c"));
  for (const [i, tone] of ["#b39c84", "#8f8a86", "#c2a98a", "#9c8a78"].entries()) {
    const a = i * 1.57 + 0.5;
    const at: Triple = [Math.cos(a) * 0.2, 0.3 + (i % 2) * 0.08, Math.sin(a) * 0.2];
    for (let k = 0; k < 3; k++) parts.push(petal(at, a + k * 2.094, 0.14, 0.05, 0.17, tone));
  }
  return combine(parts);
}

/** 干嫩芽：贴着地面散开的三小撮。 */
function shoots(tones: readonly [string, string], tint = 0): BufferGeometry {
  const parts: BufferGeometry[] = [];
  for (const [x, z, n] of [[-0.18, 0.12, 4], [0.22, 0.16, 3], [0.04, -0.24, 3]] as const) {
    for (let k = 0; k < n; k++) {
      parts.push(petal([x, 0.015, z], (k * 6.283) / n + x * 9, 0.17, 0.1, 0.14, tones[k % 2]!, 0.3, tint));
    }
  }
  return combine(parts);
}

/** 干藤：贴着背后墙面的两根茎，挂几片枯叶。 */
function dryVine(): BufferGeometry {
  const parts = [-0.18, 0.17].map((x) =>
    finish(tube([v(x, 0, -0.44), v(x + 0.07, 0.5, -0.42), v(x, 1, -0.44)], [0.045, 0.045, 0.045], 4), { color: "#8a6a45" }),
  );
  for (const [i, [x, y]] of [[-0.2, 0.92], [0.24, 0.74], [-0.02, 0.56], [0.2, 0.32]].entries()) {
    const g = blade({
      bend: (t) => v(x! + (i % 2 ? 0.07 : -0.07) * t, y! - 0.36 * t, -0.38 + 0.12 * Math.sin(t * 2.6)),
      width: (t) => 0.3 * Math.sin(0.55 + t * 2.4),
      across: v(1, 0, 0),
      steps: 2,
      lift: 0.3,
    });
    parts.push(finish(g, { color: ["#c07a56", "#b8925e", "#a8603f", "#c99a68"][i]!, sway: 0.15 }));
  }
  return combine(parts);
}

/** 活的草：一圈往外翻的宽叶，中间几片直立。整丛随主色。 */
function lowGrass(): BufferGeometry {
  const parts = Array.from({ length: 9 }, (_, i) => {
    const a = i * 2.39996;
    const [dx, dz] = [Math.cos(a), Math.sin(a)];
    const [out, height] = i >= 6 ? [0.12, 0.66] : [0.4 + (i % 2) * 0.05, 0.5 - (i % 3) * 0.1];
    const tone = mixed(grey(0.5), grey(1));
    const g = blade({
      bend: (t) => v(dx * (0.04 + out * t), height * Math.sin(t * 1.8), dz * (0.04 + out * t)),
      width: (t) => 0.28 * Math.sin(0.5 + t * 2.6),
      across: v(-dz, 0, dx),
      steps: 2,
      lift: 0.7,
    });
    return finish(g, { color: (at) => tone(at.y / height), tint: 1, sway: 0.7 });
  });
  return combine(parts);
}

/** 活的花：绿叶不变，四朵花随主色。 */
function lowFlower(): BufferGeometry {
  const parts = [0, 1, 2, 3, 4].map((i) => petal([0, 0.02, 0], i * 1.257, 0.42, 0.26, 0.24, i % 2 ? "#8cc152" : "#6fa844"));
  for (let i = 0; i < 4; i++) {
    const a = i * 1.57 + 0.5;
    const at: Triple = [Math.cos(a) * 0.2, 0.34 + (i % 2) * 0.1, Math.sin(a) * 0.2];
    for (let k = 0; k < 3; k++) parts.push(petal(at, a + k * 2.094, 0.17, 0.05, 0.2, grey(i % 2 ? 1 : 0.88), 0.5, 1));
  }
  return combine(parts);
}

/** 随主色的一根藤，挂几片叶，贴着背后的墙。 */
function lowVine(): BufferGeometry {
  const parts = [finish(tube([v(-0.05, 0, -0.45), v(0.05, 0.5, -0.43), v(-0.05, 1, -0.45)], [0.035, 0.035, 0.035], 4), { color: grey(0.55), tint: 1 })];
  for (let i = 0; i < 5; i++) {
    const [x, y] = [[-0.26, 0.2, -0.05, 0.28, -0.24][i]!, 0.98 - i * 0.16];
    const g = blade({
      bend: (t) => v(x, y - 0.34 * t, -0.42 + 0.14 * Math.sin(t * 2.6)),
      width: (t) => 0.34 * Math.sin(0.55 + t * 2.4),
      across: v(1, 0, 0),
      steps: 2,
      lift: 0.3,
    });
    parts.push(finish(g, { color: grey(0.8 + (i % 3) * 0.1), tint: 1, sway: 0.15 }));
  }
  return combine(parts);
}

/** 散在地上的零碎：贝壳、碎片、废纸。 */
function litter(): BufferGeometry {
  return combine(
    ([[-0.2, 0.14, 0.26, 0.4], [0.2, 0.2, 0.2, 1.3], [0.06, -0.2, 0.3, 2.2]] as const).map(([x, z, s, turn], i) =>
      finish(new BoxGeometry(s, 0.07, s * 0.7).rotateY(turn).translate(x, 0.035, z), { color: grey(0.82 + i * 0.09), tint: 1 }),
    ),
  );
}

/** 躺在地上的枯枝，一头分叉。 */
function stick(): BufferGeometry {
  const how = { color: "#a08b78", tile: "plank", grain: 0.3 } as const;
  return combine([
    finish(tube([v(-0.42, 0.09, 0.08), v(0.02, 0.12, -0.04), v(0.42, 0.1, 0.06)], [0.095, 0.08, 0.045], 6), how),
    finish(tube([v(0.06, 0.12, -0.04), v(0.34, 0.16, -0.26)], [0.065, 0.035], 5), how),
  ]);
}

/** 灰石头，按占的格数放大。 */
function boulder({ x, y, z }: Vec3): BufferGeometry {
  const tone = mixed("#8f8c92", "#cfccd0");
  const { geometry } = lump({ radius: 0.46, detail: 1, bumps: 6, relief: 0.35, seed: x * 3 + 1, squash: 0.8 });
  geometry.translate(0, 0.26, 0).scale(x, y, z);
  return finish(geometry, { color: (_, n) => tone(n.y * 0.45 + 0.5), tint: 1, tile: "stone", grain: 0.25 });
}

/** 横七竖八的几根木料。 */
function lumber({ x, z }: Vec3): BufferGeometry {
  return combine([
    plank([x * 0.92, 0.17, 0.2], [0, 0.085, 0.2 * z], "#c98f52", 0.12),
    plank([x * 0.86, 0.17, 0.2], [0, 0.085, -0.2 * z], "#b57c42", -0.16),
    plank([x * 0.8, 0.15, 0.18], [0.02, 0.24, 0], "#a08366", 0.75),
  ]);
}

/** 铺在地上的两块木板。 */
function boardwalk(): BufferGeometry {
  return combine([
    plank([0.98, 0.09, 0.47], [0, 0.045, 0.245], "#e3ab72"),
    plank([0.98, 0.09, 0.47], [0, 0.045, -0.245], "#d79d63"),
  ]);
}

/** 贴着背后墙面的木墙板。转角的一块两面都有。 */
function siding(corner: boolean): BufferGeometry {
  const parts = [0, 1, 2, 3].map((i) =>
    plank([0.235, 0.98 - (i % 2) * 0.05, 0.1], [-0.375 + i * 0.25, 0.49, -0.44], i % 2 ? "#cf8f3f" : "#dda04c"),
  );
  if (corner) {
    for (let i = 0; i < 4; i++) {
      parts.push(plank([0.1, 0.98 - (i % 2) * 0.05, 0.235], [-0.44, 0.49, -0.375 + i * 0.25], i % 2 ? "#dda04c" : "#cf8f3f"));
    }
  }
  return combine(parts);
}

/** 枯掉的矮树篱：一把叉开的细枝，还剩一片叶。 */
function dryBush(): BufferGeometry {
  const how = { color: "#8f7a6c" } as const;
  const parts = [finish(tube([v(0, 0, 0), v(0, 0.34, 0)], [0.15, 0.1], 6), how)];
  for (let i = 0; i < 5; i++) {
    const [x, z] = [Math.cos(i * 1.257), Math.sin(i * 1.257)];
    const high = 0.72 + (i % 2) * 0.16;
    parts.push(finish(tube([v(0, 0.26, 0), v(x * 0.27, 0.46, z * 0.27), v(x * 0.34, high, z * 0.34)], [0.08, 0.065, 0.03], 5), how));
  }
  parts.push(petal([0.3, 0.7, 0.05], 0.4, 0.16, 0.12, 0.16, "#e2cf3c"));
  return combine(parts);
}

/** 码头桩：灰色的头脚，中间浅色。 */
function harborPole(): BufferGeometry {
  const ring = (from: number, to: number, r: number, color: string) =>
    finish(tube([v(0, from, 0), v(0, to, 0)], [r, r], 10), { color });
  return combine([
    ring(0, 0.16, 0.22, "#8d8f9c"),
    ring(0.16, 0.66, 0.16, "#dfeaf0"),
    ring(0.66, 0.76, 0.22, "#8d8f9c"),
    ring(0.76, 0.96, 0.2, "#a3a5b0"),
  ]);
}

/** 风车：石头底座上一根柱，四片朝 +z 的帆。 */
function windmill({ x, y }: Vec3): BufferGeometry {
  const hub = y * 0.62;
  const parts = [
    boulder({ x: 1.3, y: 0.9, z: 1.3 }),
    plank([0.32, hub + 0.2, 0.32], [0, (hub + 0.2) / 2, 0], "#c08a55"),
    plank([0.3, 0.3, 0.5], [0, hub, 0.3], "#a87545"),
  ];
  const long = Math.min(x * 0.75, y - hub);
  for (let i = 0; i < 4; i++) {
    const sail = new BoxGeometry(0.42, long, 0.06).translate(0, long / 2 + 0.12, 0).rotateZ(i * (Math.PI / 2) + 0.2);
    parts.push(finish(sail.translate(0, hub, 0.52), { color: i % 2 ? "#f3e6c4" : "#eed9a8", tile: "weave", grain: 0.3 }));
  }
  return combine(parts);
}

/** 水车：两道轮圈之间一圈叶板，轮轴沿 z。 */
function waterwheel({ y, z }: Vec3): BufferGeometry {
  const r = y * 0.46;
  const mid = y / 2;
  const parts: BufferGeometry[] = [plank([0.24, 0.24, z * 0.95], [0, mid, 0], "#8f6238")];
  for (let i = 0; i < 12; i++) {
    const a = (i / 12) * Math.PI * 2;
    const place = (g: BoxGeometry) => g.rotateZ(a).translate(0, mid, 0);
    parts.push(finish(place(new BoxGeometry(0.1, 0.5, z * 0.7).translate(0, r - 0.2, 0)), { color: "#c98f58", tile: "plank", grain: 0.4 }));
    for (const side of [-1, 1]) {
      const rim = place(new BoxGeometry(r * 0.5, 0.16, 0.1).translate(0, r * 0.88, side * z * 0.35));
      parts.push(finish(rim, { color: "#b67c48", tile: "plank", grain: 0.4 }));
      if (i % 2 === 0) {
        parts.push(finish(place(new BoxGeometry(0.12, r * 0.9, 0.08).translate(0, r * 0.45, side * z * 0.35)), { color: "#a56e3e" }));
      }
    }
  }
  return combine(parts);
}

/** 自己画的一种样子，有些部分随主色变。以占地的底面中心为原点，正面朝 +z。 */
interface Solo {
  readonly build: (size: Vec3) => BufferGeometry;
  /** 转角和大小随位置变动的程度，成片时不会一模一样。要对齐的（楼梯、墙板）为 0。 */
  readonly loose: number;
  /** 矮小成片的不投影子，看全岛时也不画：那时一件不到两个像素。 */
  readonly small: boolean;
}
export const SOLO: Record<string, Solo> = {
  "bare-tree": { build: bareTree, loose: 1, small: false },
  "wood-stairs": { build: woodStairs, loose: 0, small: false },
  "stone-stairs": { build: stoneStairs, loose: 0, small: false },
  "dry-grass": { build: dryGrass, loose: 1.4, small: true },
  "dry-flower": { build: dryFlower, loose: 1.4, small: true },
  "dry-shoots": { build: () => shoots(["#a9733f", "#c98f5c"]), loose: 1.4, small: true },
  "low-grass": { build: lowGrass, loose: 1.4, small: true },
  "low-flower": { build: lowFlower, loose: 1.4, small: true },
  "low-shoots": { build: () => shoots([grey(0.75), grey(1)], 1), loose: 1.4, small: true },
  "low-vine": { build: lowVine, loose: 0, small: true },
  litter: { build: litter, loose: 1.4, small: true },
  "dry-vine": { build: dryVine, loose: 0, small: true },
  "dry-bush": { build: dryBush, loose: 1, small: false },
  stick: { build: stick, loose: 1.4, small: true },
  boulder: { build: boulder, loose: 1.4, small: false },
  lumber: { build: lumber, loose: 0.6, small: false },
  boardwalk: { build: boardwalk, loose: 0, small: false },
  siding: { build: () => siding(false), loose: 0, small: false },
  "siding-corner": { build: () => siding(true), loose: 0, small: false },
  "harbor-pole": { build: harborPole, loose: 0, small: false },
  windmill: { build: windmill, loose: 0, small: false },
  waterwheel: { build: waterwheel, loose: 0, small: false },
};
