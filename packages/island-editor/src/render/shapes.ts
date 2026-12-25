import { BufferGeometry, Color, Float32BufferAttribute } from "three";
import { mergeGeometries, mergeVertices } from "three/examples/jsm/utils/BufferGeometryUtils.js";
import type { Placeable, Vec3 } from "../core";

// 默认外观全部由代码生成。模型以底面中心为原点，正面朝 +z，不超出目录尺寸。

type P3 = [number, number, number];

/** 带倒角的长方体。`tone` 是相对物件主色的明暗。 */
export function chamferBox(size: P3, center: P3, bevel: number, tone = 1): BufferGeometry {
  const half = size.map((s) => s / 2) as P3;
  const b = Math.min(bevel, ...half.map((h) => h * 0.45));
  const position: number[] = [];
  const normal: number[] = [];
  const uv: number[] = [];

  const corner = (axis: number, sign: P3): P3 =>
    [0, 1, 2].map((k) => sign[k]! * (half[k]! - (k === axis ? 0 : b))) as P3;
  const face = (points: P3[], n: P3) => {
    const [p, q, r] = points as [P3, P3, P3];
    const u = [q[0] - p[0], q[1] - p[1], q[2] - p[2]] as P3;
    const v = [r[0] - p[0], r[1] - p[1], r[2] - p[2]] as P3;
    const facing =
      (u[1] * v[2] - u[2] * v[1]) * n[0] +
      (u[2] * v[0] - u[0] * v[2]) * n[1] +
      (u[0] * v[1] - u[1] * v[0]) * n[2];
    const order = facing > 0 ? points : [...points].reverse();
    const length = Math.hypot(...n);
    const major = n.map(Math.abs).indexOf(Math.max(...n.map(Math.abs)));
    for (let i = 1; i + 1 < order.length; i++) {
      for (const point of [order[0]!, order[i]!, order[i + 1]!]) {
        position.push(point[0] + center[0], point[1] + center[1], point[2] + center[2]);
        normal.push(n[0] / length, n[1] / length, n[2] / length);
        // 按格投影，一格对应一张贴图。
        const [x, y, z] = [point[0] + half[0], point[1] + half[1], point[2] + half[2]];
        uv.push(...(major === 0 ? [z, y] : major === 1 ? [x, size[2] - z] : [x, y]));
      }
    }
  };

  for (let a = 0; a < 3; a++) {
    const [i, j] = [(a + 1) % 3, (a + 2) % 3];
    for (const s of [-1, 1]) {
      const at = (si: number, sj: number) => {
        const sign: P3 = [0, 0, 0];
        sign[a] = s;
        sign[i] = si;
        sign[j] = sj;
        return corner(a, sign);
      };
      const n: P3 = [0, 0, 0];
      n[a] = s;
      face([at(-1, -1), at(1, -1), at(1, 1), at(-1, 1)], n);
      // 与轴 a、i 相交的棱。
      for (const t of [-1, 1]) {
        const edge = (axis: number, sj: number) => {
          const sign: P3 = [0, 0, 0];
          sign[a] = s;
          sign[i] = t;
          sign[j] = sj;
          return corner(axis, sign);
        };
        const m: P3 = [0, 0, 0];
        m[a] = s;
        m[i] = t;
        face([edge(a, -1), edge(a, 1), edge(i, 1), edge(i, -1)], m);
      }
    }
  }
  for (const x of [-1, 1])
    for (const y of [-1, 1])
      for (const z of [-1, 1]) {
        const s: P3 = [x, y, z];
        face([corner(0, s), corner(1, s), corner(2, s)], s);
      }

  const geometry = new BufferGeometry();
  geometry.setAttribute("position", new Float32BufferAttribute(position, 3));
  geometry.setAttribute("normal", new Float32BufferAttribute(normal, 3));
  geometry.setAttribute("uv", new Float32BufferAttribute(uv, 2));
  const tones = new Array<number>(position.length).fill(tone);
  geometry.setAttribute("color", new Float32BufferAttribute(tones, 3));
  return mergeVertices(geometry);
}

function join(parts: BufferGeometry[]): BufferGeometry {
  const merged = mergeGeometries(parts);
  for (const p of parts) p.dispose();
  return merged;
}

export type ShapeKind =
  "block" | "furniture" | "fence" | "lamp" | "ornament" | "pavilion" | "crate";

export const MAX_FENCE_POSTS = 64;

const KIND_BY_CATEGORY: Record<string, ShapeKind> = {
  方块: "block",
  家具: "furniture",
  栅栏: "fence",
  照明: "lamp",
  装饰: "ornament",
  套组: "pavilion",
};

export function shapeKind(p: Placeable): ShapeKind {
  return KIND_BY_CATEGORY[p.category] ?? (p.size.y === 1 ? "block" : "crate");
}

export function buildShape(kind: ShapeKind, { x: w, y: h, z: d }: Vec3): BufferGeometry {
  const box = (size: P3, at: P3, tone = 1, bevel = 0.03) => chamferBox(size, at, bevel, tone);
  const corners = (inset: number): [number, number][] =>
    [-1, 1].flatMap((x) =>
      [-1, 1].map((z) => [x * (w / 2 - inset), z * (d / 2 - inset)] as [number, number]),
    );
  switch (kind) {
    case "block":
      return box([w, h, d], [0, h / 2, 0], 1, 0.055);
    case "furniture": {
      // 靠背在后侧，朝向一眼可辨。
      const seat = Math.min(h * 0.5, 0.52);
      return join([
        ...corners(0.14).map(([x, z]) => box([0.13, seat, 0.13], [x, seat / 2, z], 0.62)),
        box([w - 0.1, 0.13, d - 0.1], [0, seat, 0], 1.08),
        box([w - 0.1, 0.2, 0.1], [0, h - 0.17, -d / 2 + 0.11], 0.92),
        ...[-1, 1].map((s) =>
          box(
            [0.1, h - seat - 0.08, 0.09],
            [s * (w / 2 - 0.16), (h + seat) / 2, -d / 2 + 0.11],
            0.68,
          ),
        ),
      ]);
    }
    case "fence": {
      const count = Math.min(Math.max(2, Math.floor(w) + 1), MAX_FENCE_POSTS);
      const posts = Array.from(
        { length: count },
        (_, i) => (i / (count - 1)) * w - w / 2,
      );
      return join([
        ...posts.map((x) => {
          const at = Math.min(w / 2 - 0.08, Math.max(-w / 2 + 0.08, x));
          return box([0.15, h * 0.94, 0.15], [at, h * 0.47, 0], 0.78);
        }),
        box([w, 0.12, 0.08], [0, h * 0.72, 0.03], 1.08),
        box([w, 0.12, 0.08], [0, h * 0.36, 0.03], 1),
      ]);
    }
    case "lamp":
      return join([
        box([0.34, h * 0.5, 0.08], [0, h * 0.5, -d / 2 + 0.05], 0.5),
        box([0.1, 0.09, d * 0.42], [0, h * 0.7, -d * 0.22], 0.5),
        box([0.36, 0.08, 0.36], [0, h * 0.78, d * 0.05], 0.55),
        box([0.28, h * 0.32, 0.28], [0, h * 0.58, d * 0.05], 1.35, 0.06),
        box([0.32, 0.06, 0.32], [0, h * 0.4, d * 0.05], 0.55),
      ]);
    case "ornament":
      return join([
        box([w * 0.8, h * 0.1, d * 0.8], [0, h * 0.05, 0], 0.78, 0.05),
        box([w * 0.34, h * 0.4, d * 0.34], [0, h * 0.3, 0], 0.95, 0.05),
        box([w * 0.66, h * 0.07, d * 0.66], [0, h * 0.53, 0], 0.82, 0.04),
        box([w * 0.46, h * 0.2, d * 0.46], [0, h * 0.665, 0], 1.18, 0.04),
        box([w * 0.92, h * 0.09, d * 0.92], [0, h * 0.81, 0], 0.74, 0.08),
        box([w * 0.5, h * 0.09, d * 0.5], [0, h * 0.9, 0], 0.86, 0.06),
      ]);
    case "pavilion":
      return join([
        box([w - 0.06, 0.22, d - 0.06], [0, 0.11, 0], 0.72, 0.05),
        ...corners(0.32).map(([x, z]) =>
          box([0.2, h - 0.8, 0.2], [x, (h - 0.6) / 2 + 0.1, z], 0.86),
        ),
        box([w - 0.04, 0.2, d - 0.04], [0, h - 0.6, 0], 1.05, 0.06),
        box([w * 0.72, 0.24, d * 0.72], [0, h - 0.38, 0], 0.96, 0.08),
        box([w * 0.36, 0.26, d * 0.36], [0, h - 0.13, 0], 0.86, 0.08),
        // 台阶标出正面。
        box([w * 0.36, 0.1, 0.2], [0, 0.27, d / 2 - 0.16], 1.15),
      ]);
    case "crate":
      return join([
        box([w - 0.06, h - 0.04, d - 0.06], [0, h / 2, -0.02], 0.94, 0.05),
        box([w * 0.6, h * 0.5, 0.05], [0, h * 0.5, d / 2 - 0.03], 1.16, 0.02),
      ]);
  }
}

const PIGMENTS: Record<ShapeKind, readonly string[]> = {
  block: ["#86a6ae", "#c9ad79", "#8d9f72", "#7d8b96", "#d0cbbb", "#96798a", "#a3805c", "#b4694e"],
  furniture: ["#b48456", "#a56f4b", "#c39f6c", "#8f7560"],
  fence: ["#b5936a", "#9b7a58"],
  lamp: ["#cfb780", "#c9c2a8"],
  ornament: ["#99a29c", "#a89f92", "#8b98a3"],
  pavilion: ["#a9735b", "#7f9384"],
  crate: ["#a58d74", "#8a969b", "#a08080"],
};

/** 名称里写明材质或颜色时，默认主色与之相符。 */
const NAMED: readonly [RegExp, string][] = [
  [/红/, "#b4614a"],
  [/绿|草|苔|叶/, "#839a66"],
  [/蓝|水|冰/, "#7fa3b3"],
  [/黄|沙|金/, "#cbab6d"],
  [/白|雪/, "#d6d3c8"],
  [/黑|煤|铁/, "#5f676c"],
  [/木|竹/, "#b18555"],
  [/石|岩/, "#939b98"],
];

/** 名称没有提示时，由 asset_key 稳定地选出默认主色。 */
export function defaultColor(p: Placeable): Color {
  const named = NAMED.find(([pattern]) => pattern.test(p.name));
  if (named) return new Color(named[1]);
  let hash = 2166136261;
  for (let i = 0; i < p.assetKey.length; i++) {
    hash = Math.imul(hash ^ p.assetKey.charCodeAt(i), 16777619) >>> 0;
  }
  const pool = PIGMENTS[shapeKind(p)];
  return new Color(pool[hash % pool.length]);
}
