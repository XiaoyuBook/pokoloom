import { type Terrain, distanceTransform } from "../../core";

/** 地形以外也留一圈，浪花能推到岛外。 */
export const SHORE_MARGIN = 20;
/** 离岸距离的上限，超过后不再区分。 */
export const SHORE_REACH = 16;

export interface ShoreMap {
  readonly width: number;
  readonly height: number;
  /** 每格的采样数。 */
  readonly scale: number;
  /** 每个像素两个字节：地面高度，以及到最近陆地的距离（满值为 SHORE_REACH 格）。 */
  readonly data: Uint8Array;
}

/** 水面着色要用的两样东西：水有多深，离岸多远。 */
export function shoreMap(terrain: Terrain): ShoreMap {
  const scale = Math.max(terrain.width, terrain.depth) <= 256 ? 2 : 1;
  const width = (terrain.width + SHORE_MARGIN * 2) * scale;
  const height = (terrain.depth + SHORE_MARGIN * 2) * scale;
  const far = 1e12;
  const squared = new Float64Array(width * height);
  const data = new Uint8Array(width * height * 2);
  for (let y = 0; y < height; y++) {
    const z = Math.floor(y / scale) - SHORE_MARGIN;
    for (let x = 0; x < width; x++) {
      const cx = Math.floor(x / scale) - SHORE_MARGIN;
      const i = y * width + x;
      const wet = !terrain.inside(cx, z) || terrain.waterAt(cx, z) > 0;
      squared[i] = wet ? far : 0;
      // 地面可能低于 0（空白平台四周），整体抬高后存放。
      data[i * 2] = terrain.height(cx, z) - terrain.floor;
    }
  }
  distanceTransform(squared, width, height);
  for (let i = 0; i < squared.length; i++) {
    // 减去半个采样，让岸线正好落在方块边缘。
    const cells = Math.max(0, Math.sqrt(squared[i]!) - 0.5) / scale;
    data[i * 2 + 1] = Math.round((Math.min(SHORE_REACH, cells) / SHORE_REACH) * 255);
  }
  return { width, height, scale, data };
}
