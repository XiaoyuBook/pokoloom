import { type Terrain, distanceTransform } from "../../core";

/** 地形以外也留一圈，浪花能推到岛外。 */
export const SHORE_MARGIN = 20;
/** 离岸距离的上限，超过后不再区分。 */
export const SHORE_REACH = 16;
/** 水深每格记多少，一个字节最多记到 31 格多。 */
export const DEPTH_STEP = 8;

export interface ShoreMap {
  readonly width: number;
  readonly height: number;
  /** 每格的采样数。 */
  readonly scale: number;
  /**
   * 每个像素四个字节：水有多深（每格 `DEPTH_STEP`）、到最近陆地的距离（满值为 SHORE_REACH 格）、
   * 水往东流多快、往南流多快（128 为不动，满值为最快）。
   */
  readonly data: Uint8Array<ArrayBuffer>;
}

/** 这一列有水时的水面高度，没有为 0。 */
const levelOf = (terrain: Terrain, i: number) => (terrain.water[i]! > terrain.ground[i]! ? terrain.water[i]! : 0);

/**
 * 高处的水往哪边流：每列两个数，东、南方向的分量，长度不超过 1；不流动的地方是 0。
 * 水从比旁边高的地方溢出去，同一片水面上的水都朝最近的溢出口流，越近越快。
 * 海和没有出口的水潭不流动。
 */
export function flowField(terrain: Terrain): Float32Array {
  const { width, depth, ground, sea } = terrain;
  const flow = new Float32Array(width * depth * 2);
  const away = new Int32Array(width * depth).fill(-1);
  const queue: number[] = [];
  const SIDES = [
    [1, 0],
    [-1, 0],
    [0, 1],
    [0, -1],
  ] as const;
  for (let z = 0; z < depth; z++) {
    for (let x = 0; x < width; x++) {
      const i = z * width + x;
      const level = levelOf(terrain, i);
      if (level === 0 || level === sea) continue;
      let [fx, fz] = [0, 0];
      for (const [dx, dz] of SIDES) {
        const [nx, nz] = [x + dx, z + dz];
        const inside = nx >= 0 && nz >= 0 && nx < width && nz < depth;
        const j = nz * width + nx;
        // 旁边的水面或地面比这里的水面低，水就往那边溢。地图以外是海。
        const next = inside ? levelOf(terrain, j) || ground[j]! : sea;
        if (next < level) [fx, fz] = [fx + dx, fz + dz];
      }
      if (fx === 0 && fz === 0) continue;
      const length = Math.hypot(fx, fz);
      flow[i * 2] = fx / length;
      flow[i * 2 + 1] = fz / length;
      away[i] = 0;
      queue.push(i);
    }
  }
  // 从溢出口往上游一圈圈推开。
  for (let head = 0; head < queue.length; head++) {
    const i = queue[head]!;
    const [x, z] = [i % width, Math.floor(i / width)];
    const level = levelOf(terrain, i);
    for (const [dx, dz] of SIDES) {
      const [nx, nz] = [x + dx, z + dz];
      if (nx < 0 || nz < 0 || nx >= width || nz >= depth) continue;
      const j = nz * width + nx;
      if (away[j] !== -1 || levelOf(terrain, j) !== level) continue;
      away[j] = away[i]! + 1;
      queue.push(j);
    }
  }
  for (const i of queue) {
    if (away[i] === 0) continue;
    const [x, z] = [i % width, Math.floor(i / width)];
    let [fx, fz] = [0, 0];
    for (const [dx, dz] of SIDES) {
      const [nx, nz] = [x + dx, z + dz];
      if (nx < 0 || nz < 0 || nx >= width || nz >= depth) continue;
      const j = nz * width + nx;
      if (away[j] !== -1 && away[j]! < away[i]!) [fx, fz] = [fx + dx, fz + dz];
    }
    const length = Math.hypot(fx, fz);
    if (length === 0) continue;
    // 离出口越远流得越慢，很远的地方只是微微在动。
    const speed = Math.max(0.2, 1 - away[i]! * 0.035);
    flow[i * 2] = (fx / length) * speed;
    flow[i * 2 + 1] = (fz / length) * speed;
  }
  return flow;
}

/** 水面着色要用的东西：水有多深，离岸多远，往哪边流。 */
export function shoreMap(terrain: Terrain): ShoreMap {
  const scale = Math.max(terrain.width, terrain.depth) <= 256 ? 2 : 1;
  const width = (terrain.width + SHORE_MARGIN * 2) * scale;
  const height = (terrain.depth + SHORE_MARGIN * 2) * scale;
  const far = 1e12;
  const squared = new Float64Array(width * height);
  const data = new Uint8Array(width * height * 4);
  const flow = flowField(terrain);
  const byte = (v: number) => Math.max(0, Math.min(255, Math.round(v)));
  for (let y = 0; y < height; y++) {
    const z = Math.floor(y / scale) - SHORE_MARGIN;
    for (let x = 0; x < width; x++) {
      const cx = Math.floor(x / scale) - SHORE_MARGIN;
      const i = y * width + x;
      const inside = terrain.inside(cx, z);
      const column = z * terrain.width + cx;
      const level = inside ? levelOf(terrain, column) : terrain.sea;
      const wet = !inside || terrain.waterAt(cx, z) > 0;
      squared[i] = wet ? far : 0;
      data[i * 4] = byte((level - terrain.height(cx, z)) * DEPTH_STEP);
      data[i * 4 + 2] = byte(128 + (inside ? flow[column * 2]! : 0) * 127);
      data[i * 4 + 3] = byte(128 + (inside ? flow[column * 2 + 1]! : 0) * 127);
    }
  }
  distanceTransform(squared, width, height);
  for (let i = 0; i < squared.length; i++) {
    // 减去半个采样，让岸线正好落在方块边缘。
    const cells = Math.max(0, Math.sqrt(squared[i]!) - 0.5) / scale;
    data[i * 4 + 1] = Math.round((Math.min(SHORE_REACH, cells) / SHORE_REACH) * 255);
  }
  return { width, height, scale, data };
}
