/** 网格坐标。x 向右，y 向上，z 朝向默认视角的观察者，单位为一格。 */
export interface Vec3 {
  readonly x: number;
  readonly y: number;
  readonly z: number;
}

/** 半开区间 [min, min + size)，与 loom_core 一致。 */
export interface Box {
  readonly min: Vec3;
  readonly size: Vec3;
}

export const ROTATIONS = [0, 90, 180, 270] as const;
/** 绕 y 轴的俯视顺时针角度（y_cw）。 */
export type Rotation = (typeof ROTATIONS)[number];

export const vec = (x: number, y: number, z: number): Vec3 => ({ x, y, z });
export const add = (a: Vec3, b: Vec3): Vec3 => vec(a.x + b.x, a.y + b.y, a.z + b.z);
export const sub = (a: Vec3, b: Vec3): Vec3 => vec(a.x - b.x, a.y - b.y, a.z - b.z);
export const same = (a: Vec3, b: Vec3): boolean => a.x === b.x && a.y === b.y && a.z === b.z;
export const volume = (size: Vec3): number => size.x * size.y * size.z;

export function turn(rotation: Rotation, steps: number): Rotation {
  return ROTATIONS[(((rotation / 90 + steps) % 4) + 4) % 4]!;
}

/**
 * 0° 时的本地格转到 `rotation` 后，在旋转后占地内的位置（仍以最小角为原点）。
 * 俯视时 +x 在右、+z 在下，所以顺时针 90° 把 +x 转到 +z。
 */
export function rotateCell(cell: Vec3, size: Vec3, rotation: Rotation): Vec3 {
  const { x, y, z } = cell;
  switch (rotation) {
    case 0:
      return cell;
    case 90:
      return vec(size.z - 1 - z, y, x);
    case 180:
      return vec(size.x - 1 - x, y, size.z - 1 - z);
    case 270:
      return vec(z, y, size.x - 1 - x);
  }
}

/** 把盒子在 `outer` 占地内整体顺时针转 90°，返回相对新占地最小角的盒子。 */
export function rotateBoxInside(box: Box, outer: Vec3): Box {
  return {
    min: vec(outer.z - box.min.z - box.size.z, box.min.y, box.min.x),
    size: vec(box.size.z, box.size.y, box.size.x),
  };
}

export function contains(outer: Box, inner: Box): boolean {
  return (["x", "y", "z"] as const).every(
    (k) =>
      inner.min[k] >= outer.min[k] && inner.min[k] + inner.size[k] <= outer.min[k] + outer.size[k],
  );
}

export function overlaps(a: Box, b: Box): boolean {
  return (["x", "y", "z"] as const).every(
    (k) => a.min[k] < b.min[k] + b.size[k] && b.min[k] < a.min[k] + a.size[k],
  );
}

/** 两个角（含端点）围成的盒子，角的先后不限。 */
export function boxBetween(a: Vec3, b: Vec3): Box {
  const min = vec(Math.min(a.x, b.x), Math.min(a.y, b.y), Math.min(a.z, b.z));
  return {
    min,
    size: vec(Math.abs(a.x - b.x) + 1, Math.abs(a.y - b.y) + 1, Math.abs(a.z - b.z) + 1),
  };
}

export function boundingBox(boxes: Iterable<Box>): Box | null {
  let lo: Vec3 | null = null;
  let hi = vec(0, 0, 0);
  for (const { min, size } of boxes) {
    const end = add(min, size);
    if (!lo) {
      lo = min;
      hi = end;
    } else {
      lo = vec(Math.min(lo.x, min.x), Math.min(lo.y, min.y), Math.min(lo.z, min.z));
      hi = vec(Math.max(hi.x, end.x), Math.max(hi.y, end.y), Math.max(hi.z, end.z));
    }
  }
  return lo && { min: lo, size: sub(hi, lo) };
}

/** 按 (y, z, x) 顺序逐格展开，与 loom_core 的 Fill::cells 相同。 */
export function* cellsOf(box: Box): Generator<Vec3> {
  const end = add(box.min, box.size);
  for (let y = box.min.y; y < end.y; y++)
    for (let z = box.min.z; z < end.z; z++)
      for (let x = box.min.x; x < end.x; x++) yield vec(x, y, z);
}

type Axis = "x" | "y" | "z";
const UNIT: Record<Axis, Vec3> = { x: vec(1, 0, 0), y: vec(0, 1, 0), z: vec(0, 0, 1) };
export const UP = UNIT.y;

/**
 * 沿射线逐格前进，返回第一个命中的结果。坐标相对网格原点，网格范围为 [0, size)。
 * 拾取只查占格表，耗时与物件总数无关。
 *
 * `face` 是射线进入这一格时穿过的面的朝外方向，起点就在格内时为 null。
 * 一路没有命中时调用 `leave`，给出最后一格和离开时穿过的面（方向朝格内）。
 */
export function raycastCells<T>(
  origin: Vec3,
  direction: Vec3,
  size: Vec3,
  hit: (x: number, y: number, z: number, face: Vec3 | null) => T | undefined,
  leave?: (cell: Vec3, face: Vec3) => T | undefined,
): T | undefined {
  /** 沿 `k` 方向前进时，迎面那个面的朝外方向。 */
  const facing = (k: Axis): Vec3 => {
    const { x, y, z } = UNIT[k];
    const s = direction[k] > 0 ? -1 : 1;
    return vec(x * s + 0, y * s + 0, z * s + 0);
  };
  let near = 0;
  let far = Infinity;
  let face: Vec3 | null = null;
  for (const k of ["x", "y", "z"] as const) {
    if (direction[k] === 0) {
      if (origin[k] < 0 || origin[k] >= size[k]) return undefined;
      continue;
    }
    const a = -origin[k] / direction[k];
    const b = (size[k] - origin[k]) / direction[k];
    if (Math.min(a, b) > near) {
      near = Math.min(a, b);
      face = facing(k);
    }
    far = Math.min(far, Math.max(a, b));
  }
  if (near >= far) return undefined;

  const start = (k: Axis) => {
    const at = Math.floor(origin[k] + direction[k] * (near + 1e-7));
    return Math.min(size[k] - 1, Math.max(0, at));
  };
  const cell = { x: start("x"), y: start("y"), z: start("z") };
  const axis = (k: Axis) => {
    const d = direction[k];
    if (d === 0) return { step: 0, next: Infinity, delta: Infinity };
    const edge = cell[k] + (d > 0 ? 1 : 0);
    return { step: Math.sign(d), next: (edge - origin[k]) / d, delta: Math.abs(1 / d) };
  };
  const axes = { x: axis("x"), y: axis("y"), z: axis("z") };
  for (;;) {
    const found = hit(cell.x, cell.y, cell.z, face);
    if (found !== undefined) return found;
    const k =
      axes.x.next <= axes.y.next
        ? axes.x.next <= axes.z.next
          ? "x"
          : "z"
        : axes.y.next <= axes.z.next
          ? "y"
          : "z";
    if (axes[k].step === 0) return undefined;
    face = facing(k);
    const next = cell[k] + axes[k].step;
    if (next < 0 || next >= size[k]) return leave?.(vec(cell.x, cell.y, cell.z), face);
    cell[k] = next;
    axes[k].next += axes[k].delta;
  }
}
