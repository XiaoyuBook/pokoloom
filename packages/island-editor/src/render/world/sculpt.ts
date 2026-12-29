import {
  BufferAttribute,
  BufferGeometry,
  Color,
  CylinderGeometry,
  Float32BufferAttribute,
  IcosahedronGeometry,
  Vector3,
} from "three";
import { mergeGeometries, mergeVertices } from "three/examples/jsm/utils/BufferGeometryUtils.js";
import { type Tile, tileIndex } from "./tiles";

// 用代码捏形状的几个基本手法。所有结果都带同样的属性，可以随意合并。

type Shade = (at: Vector3, normal: Vector3) => Color;

/** 上色，并写明这一部分怎样参与着色。 */
export interface Finish {
  readonly color: string | Shade;
  /** 随每一件自己的颜色变化的程度，0 到 1。为负时改随点缀色变化，例如花和果。 */
  readonly tint?: number;
  /** 表面的细节纹理，以及明显的程度（0 到 1）。 */
  readonly tile?: Tile;
  readonly grain?: number;
  /** 有图标贴图时改用贴图。 */
  readonly skinned?: boolean;
  /** 随风摆动的程度，越高处摆得越多。 */
  readonly sway?: number;
  /** 天黑以后自己发光的程度，0 到 1。 */
  readonly lit?: number;
}

/** 纹理编号与程度合成一个数：整数部分是编号加一，小数部分是程度。 */
const packTile = (index: number, grain = 1): number => index + 1 + grain * 0.9;

export function finish(geometry: BufferGeometry, how: Finish): BufferGeometry {
  geometry.deleteAttribute("uv");
  const g = geometry.index ? geometry : mergeVertices(geometry);
  const [position, normal] = [g.getAttribute("position"), g.getAttribute("normal")];
  const [colors, paint] = [new Float32Array(position.count * 3), new Float32Array(position.count * 4)];
  const code = how.tile === undefined ? 0 : packTile(tileIndex(how.tile), how.grain);
  const tile = how.skinned ? -code : code;
  const plain = typeof how.color === "string" ? new Color(how.color) : null;
  const [at, up] = [new Vector3(), new Vector3()];
  for (let i = 0; i < position.count; i++) {
    at.fromBufferAttribute(position, i);
    up.fromBufferAttribute(normal, i);
    (plain ?? (how.color as Shade)(at, up)).toArray(colors, i * 3);
    paint.set([how.tint ?? 0, how.sway ?? 0, tile, how.lit ?? 0], i * 4);
  }
  g.setAttribute("color", new BufferAttribute(colors, 3));
  g.setAttribute("paint", new BufferAttribute(paint, 4));
  return g;
}

export function combine(parts: BufferGeometry[]): BufferGeometry {
  const merged = mergeGeometries(parts);
  for (const p of parts) p.dispose();
  return merged;
}

export const mixed = (low: string, high: string): ((t: number) => Color) => {
  const [a, b] = [new Color(low), new Color(high)];
  return (t) => a.clone().lerp(b, Math.min(1, Math.max(0, t)));
};

/** 表面鼓起一个个小包的球：树冠、灌木和石头都用它。 */
export function lump(options: {
  readonly radius: number;
  readonly detail: number;
  /** 小包的数量与高度。 */
  readonly bumps: number;
  readonly relief: number;
  readonly seed: number;
  readonly squash?: number;
}): { geometry: BufferGeometry; rise: (at: Vector3) => number } {
  const { radius, detail, bumps, relief, seed, squash = 1 } = options;
  const centers = Array.from({ length: bumps }, (_, i) => {
    // 黄金角螺旋，均匀但不成行。
    const y = 1 - ((i + 0.5) / bumps) * 2;
    const a = i * 2.39996 + seed * 1.7;
    const r = Math.sqrt(1 - y * y);
    return new Vector3(Math.cos(a) * r, y + Math.sin(i * 12.9 + seed) * 0.12, Math.sin(a) * r).normalize();
  });
  const width = 2.6 / Math.sqrt(bumps);
  const rise = (direction: Vector3) => {
    let best = 0;
    for (const c of centers) {
      const t = 1 - Math.acos(Math.min(1, Math.max(-1, c.dot(direction)))) / width;
      best = Math.max(best, t);
    }
    return Math.max(0, best) ** 0.6;
  };
  const raw = new IcosahedronGeometry(1, detail);
  raw.deleteAttribute("normal");
  raw.deleteAttribute("uv");
  const geometry = mergeVertices(raw, 1e-4);
  raw.dispose();
  const position = geometry.getAttribute("position");
  const at = new Vector3();
  for (let i = 0; i < position.count; i++) {
    at.fromBufferAttribute(position, i).normalize();
    at.multiplyScalar(radius * (1 - relief + relief * rise(at)));
    position.setXYZ(i, at.x, at.y * squash, at.z);
  }
  geometry.computeVertexNormals();
  return {
    geometry,
    rise: (p) => rise(new Vector3(p.x, p.y / squash, p.z).normalize()),
  };
}

/** 沿一串点扫出的管子，两端封口。 */
export function tube(points: readonly Vector3[], radii: readonly number[], sides = 8): BufferGeometry {
  const position: number[] = [];
  const index: number[] = [];
  points.forEach((p, i) => {
    const ahead = points[Math.min(points.length - 1, i + 1)]!;
    const behind = points[Math.max(0, i - 1)]!;
    const axis = ahead.clone().sub(behind).normalize();
    // 参照方向不能与管子平行。
    const aside = Math.abs(axis.z) > 0.9 ? new Vector3(1, 0, 0) : new Vector3(0, 0, 1);
    const right = aside.cross(axis).normalize();
    const back = axis.clone().cross(right);
    for (let k = 0; k < sides; k++) {
      const a = (k / sides) * Math.PI * 2;
      const v = p
        .clone()
        .addScaledVector(right, Math.cos(a) * radii[i]!)
        .addScaledVector(back, Math.sin(a) * radii[i]!);
      position.push(v.x, v.y, v.z);
    }
    if (i === 0) return;
    for (let k = 0; k < sides; k++) {
      const [a, b] = [(i - 1) * sides + k, (i - 1) * sides + ((k + 1) % sides)];
      index.push(a, b, b + sides, a, b + sides, a + sides);
    }
  });
  // 端面用自己的一圈顶点，棱上的明暗才分明。
  for (const [ring, order] of [
    [0, -1],
    [points.length - 1, 1],
  ] as const) {
    const base = position.length / 3;
    position.push(...position.slice(ring * sides * 3, (ring + 1) * sides * 3));
    for (let k = 1; k + 1 < sides; k++) {
      index.push(base, ...(order > 0 ? [base + k, base + k + 1] : [base + k + 1, base + k]));
    }
  }
  const g = new BufferGeometry();
  g.setAttribute("position", new Float32BufferAttribute(position, 3));
  g.setIndex(index);
  g.computeVertexNormals();
  return g;
}

/**
 * 一片弯曲的叶子：中线由 `bend` 给出，宽度由 `width` 给出。正反两面都画，
 * `lift` 是法线偏向天空的程度，偏得越多明暗越柔和。
 */
export function blade(options: {
  readonly bend: (t: number) => Vector3;
  readonly width: (t: number) => number;
  readonly across: Vector3;
  readonly steps: number;
  /** 沿中线折起的高度，0 为平的。 */
  readonly fold?: number;
  readonly lift?: number;
}): BufferGeometry {
  const { bend, width, across, steps, fold = 0, lift = 0.6 } = options;
  const position: number[] = [];
  const index: number[] = [];
  const span = fold === 0 ? 2 : 3;
  for (let i = 0; i <= steps; i++) {
    const t = i / steps;
    const [at, w] = [bend(t), width(t) / 2];
    const side = across.clone().multiplyScalar(w);
    const [l, r] = [at.clone().sub(side), at.clone().add(side)];
    if (fold !== 0) {
      const down = fold * w;
      l.y -= down;
      r.y -= down;
      position.push(l.x, l.y, l.z, at.x, at.y, at.z, r.x, r.y, r.z);
    } else {
      position.push(l.x, l.y, l.z, r.x, r.y, r.z);
    }
    if (i === 0) continue;
    for (let k = 0; k + 1 < span; k++) {
      const [a, b] = [(i - 1) * span + k, (i - 1) * span + k + 1];
      index.push(a, b, b + span, a, b + span, a + span);
    }
  }
  const g = new BufferGeometry();
  g.setAttribute("position", new Float32BufferAttribute(position, 3));
  g.setIndex(index);
  g.computeVertexNormals();
  const normal = g.getAttribute("normal");
  const n = new Vector3();
  for (let i = 0; i < normal.count; i++) {
    n.fromBufferAttribute(normal, i);
    if (n.y < 0) n.negate();
    n.lerp(new Vector3(0, 1, 0), lift).normalize();
    normal.setXYZ(i, n.x, n.y, n.z);
  }
  // 背面沿用同样的法线，从下面看也不会发黑。
  const count = normal.count;
  const both = new BufferGeometry();
  for (const name of ["position", "normal"] as const) {
    const from = g.getAttribute(name).array as Float32Array;
    const to = new Float32Array(from.length * 2);
    to.set(from);
    to.set(from, from.length);
    both.setAttribute(name, new BufferAttribute(to, 3));
  }
  const back: number[] = [];
  for (let i = 0; i < index.length; i += 3) {
    back.push(index[i]! + count, index[i + 2]! + count, index[i + 1]! + count);
  }
  both.setIndex([...index, ...back]);
  g.dispose();
  return both;
}

/**
 * 由网格上的点连成的曲面。`at(i, j)` 给出第 `j` 行第 `i` 个点，
 * 从正面看行内从左到右、行与行从下到上。`both` 时反面也画。
 */
export function sheet(
  columns: number,
  rows: number,
  at: (i: number, j: number) => Vector3,
  both = false,
): BufferGeometry {
  const position: number[] = [];
  const index: number[] = [];
  for (let j = 0; j < rows; j++) {
    for (let i = 0; i < columns; i++) {
      position.push(...at(i, j));
      if (i === 0 || j === 0) continue;
      const [a, b] = [(j - 1) * columns + i - 1, j * columns + i - 1];
      index.push(a, a + 1, b + 1, a, b + 1, b);
    }
  }
  const g = new BufferGeometry();
  g.setAttribute("position", new Float32BufferAttribute(position, 3));
  g.setIndex(index);
  g.computeVertexNormals();
  if (!both) return g;
  const back = g.clone();
  back.setIndex(index.map((_, i) => index[i - (i % 3) + 2 - (i % 3)]!));
  back.computeVertexNormals();
  return combine([g, back]);
}

/** 由平的三角形和四边形拼成，每个面的明暗各自独立。顶点从正面看按逆时针排列。 */
export function facets(faces: readonly (readonly Vector3[])[]): BufferGeometry {
  const position = faces.flatMap((face) =>
    face.slice(2).flatMap((c, i) => [...face[0]!, ...face[i + 1]!, ...c]),
  );
  const g = new BufferGeometry();
  g.setAttribute("position", new Float32BufferAttribute(position, 3));
  g.computeVertexNormals();
  return g;
}

/** 沿过原点的平面切开，留下 `normal` 指向的一侧。切口敞着。 */
export function slice(geometry: BufferGeometry, normal: Vector3): BufferGeometry {
  const flat = geometry.index ? geometry.toNonIndexed() : geometry;
  const layers = Object.entries(flat.attributes).map(([name, { array, itemSize }]) => ({
    name,
    from: array,
    size: itemSize,
    to: [] as number[],
  }));
  const spots = flat.getAttribute("position");
  const side = (i: number) =>
    spots.getX(i) * normal.x + spots.getY(i) * normal.y + spots.getZ(i) * normal.z;
  for (let i = 0; i < spots.count; i += 3) {
    const far = [side(i), side(i + 1), side(i + 2)] as const;
    if (far.every((v) => v < 0)) continue;
    // 每个角记成“从哪个点往哪个点走多远”，整块留下的三角形原样保留。
    const corners: (readonly [number, number, number])[] = [];
    for (let k = 0; k < 3; k++) {
      const next = (k + 1) % 3;
      const [a, b] = [far[k]!, far[next]!];
      if (a >= 0) corners.push([i + k, i + k, 0]);
      if (a >= 0 !== b >= 0) corners.push([i + k, i + next, a / (a - b)]);
    }
    for (let k = 1; k + 1 < corners.length; k++) {
      for (const [a, b, t] of [corners[0]!, corners[k]!, corners[k + 1]!]) {
        for (const { from, size, to } of layers) {
          for (let c = 0; c < size; c++) {
            const v = from[a * size + c]!;
            to.push(v + (from[b * size + c]! - v) * t);
          }
        }
      }
    }
  }
  const g = new BufferGeometry();
  for (const { name, to, size } of layers) g.setAttribute(name, new Float32BufferAttribute(to, size));
  // 与切开前一样带索引，才能和别的部分合并。
  g.setIndex(Array.from({ length: g.getAttribute("position").count }, (_, i) => i));
  geometry.dispose();
  return g;
}

export function disc(radius: number, height: number, sides: number): BufferGeometry {
  return new CylinderGeometry(radius, radius * 0.96, height, sides, 1);
}

/** 圆角长方体，中心在 `at`。棱和角都是圆的，法线连续，明暗过渡柔和。 */
export function roundBox(
  size: readonly [number, number, number],
  at: readonly [number, number, number],
  radius: number,
): BufferGeometry {
  const half = size.map((s) => s / 2) as [number, number, number];
  const r = Math.min(radius, ...half.map((h) => h * 0.96));
  const position: number[] = [];
  const normal: number[] = [];
  const index: number[] = [];
  for (let axis = 0; axis < 3; axis++) {
    const [i, j] = [(axis + 1) % 3, (axis + 2) % 3] as [number, number];
    for (const sign of [-1, 1]) {
      const base = position.length / 3;
      for (const v of [-half[j]!, r - half[j]!, half[j]! - r, half[j]!]) {
        for (const u of [-half[i]!, r - half[i]!, half[i]! - r, half[i]!]) {
          const p: [number, number, number] = [0, 0, 0];
          p[axis] = sign * half[axis]!;
          p[i] = u;
          p[j] = v;
          // 立方体表面的点压到圆角面上。
          const core = p.map((c, k) => Math.min(half[k]! - r, Math.max(r - half[k]!, c)));
          const n = p.map((c, k) => c - core[k]!) as [number, number, number];
          const length = Math.hypot(...n) || 1;
          normal.push(...n.map((c) => c / length));
          position.push(...core.map((c, k) => c + (n[k]! / length) * r + at[k]!));
        }
      }
      for (let b = 0; b < 3; b++) {
        for (let a = 0; a < 3; a++) {
          const [p, q] = [base + b * 4 + a, base + b * 4 + a + 1];
          const [s, t] = [q + 4, p + 4];
          index.push(...(sign > 0 ? [p, q, s, p, s, t] : [p, s, q, p, t, s]));
        }
      }
    }
  }
  const g = new BufferGeometry();
  g.setAttribute("position", new Float32BufferAttribute(position, 3));
  g.setAttribute("normal", new Float32BufferAttribute(normal, 3));
  g.setIndex(index);
  return g;
}
