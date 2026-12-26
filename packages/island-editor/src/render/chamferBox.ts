import { BufferGeometry, Float32BufferAttribute } from "three";
import { mergeVertices } from "three/examples/jsm/utils/BufferGeometryUtils.js";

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
