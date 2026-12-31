import {
  DataTexture,
  LinearFilter,
  LinearMipmapLinearFilter,
  RGBAFormat,
  RepeatWrapping,
  UnsignedByteType,
} from "three";

/** 水纹贴图的边长。上下左右都能无缝接上。 */
export const RIPPLE_SIDE = 128;

/** 不依赖随机数发生器的散列，同样的输入总是同样的结果。 */
function hash(x: number, y: number, seed: number): number {
  let h = (Math.imul(x, 374761393) + Math.imul(y, 668265263) + Math.imul(seed, 2147483647)) | 0;
  h = Math.imul(h ^ (h >>> 13), 1274126177);
  return ((h ^ (h >>> 16)) >>> 0) / 4294967296;
}

/**
 * 到最近两个散点的距离之差：在两片之间的分界线上为 0，越往一片的中间越大。
 * 画出来是一张不规则的网，水面的波纹和水底的光斑都用它。
 */
function webs(side: number, cells: number, seed: number): Float32Array {
  const out = new Float32Array(side * side);
  const size = side / cells;
  const wrap = (i: number) => ((i % cells) + cells) % cells;
  for (let y = 0; y < side; y++) {
    for (let x = 0; x < side; x++) {
      const [cx, cy] = [Math.floor(x / size), Math.floor(y / size)];
      let [first, second] = [Infinity, Infinity];
      for (let j = -1; j <= 1; j++) {
        for (let i = -1; i <= 1; i++) {
          const [gx, gy] = [cx + i, cy + j];
          const px = (gx + 0.15 + 0.7 * hash(wrap(gx), wrap(gy), seed)) * size;
          const py = (gy + 0.15 + 0.7 * hash(wrap(gx), wrap(gy), seed + 1)) * size;
          const d = Math.hypot(px - x - 0.5, py - y - 0.5);
          if (d < first) [first, second] = [d, first];
          else if (d < second) second = d;
        }
      }
      out[y * side + x] = (second - first) / size;
    }
  }
  return out;
}

/** 平滑的起伏，`across`、`down` 是两个方向上各有多少个起伏。 */
function swell(side: number, across: number, down: number, seed: number): Float32Array {
  const out = new Float32Array(side * side);
  const ease = (t: number) => t * t * (3 - 2 * t);
  for (let y = 0; y < side; y++) {
    for (let x = 0; x < side; x++) {
      const [u, v] = [(x / side) * across, (y / side) * down];
      const [iu, iv] = [Math.floor(u), Math.floor(v)];
      const [fu, fv] = [ease(u - iu), ease(v - iv)];
      const at = (i: number, j: number) => hash((iu + i) % across, (iv + j) % down, seed);
      out[y * side + x] =
        (at(0, 0) * (1 - fu) + at(1, 0) * fu) * (1 - fv) + (at(0, 1) * (1 - fu) + at(1, 1) * fu) * fv;
    }
  }
  return out;
}

let painted: Uint8Array<ArrayBuffer> | null = null;

/**
 * 水纹：红是一张网（0 在网线上），绿是缓慢的起伏，蓝是竖着拉长的水丝，不透明度是另一张疏一些的网。
 * 只算一次，各处共用同一份数据。
 */
export function rippleData(): Uint8Array<ArrayBuffer> {
  if (painted) return painted;
  const side = RIPPLE_SIDE;
  const fine = webs(side, 9, 11);
  const coarse = webs(side, 5, 23);
  const slow = swell(side, 6, 6, 37);
  const slower = swell(side, 3, 3, 41);
  const streak = swell(side, 24, 3, 53);
  const thin = swell(side, 48, 5, 59);
  const data = new Uint8Array(side * side * 4);
  const byte = (v: number) => Math.max(0, Math.min(255, Math.round(v * 255)));
  for (let i = 0; i < side * side; i++) {
    data[i * 4] = byte(fine[i]! * 2.4);
    data[i * 4 + 1] = byte(slow[i]! * 0.6 + slower[i]! * 0.4);
    data[i * 4 + 2] = byte(streak[i]! * 0.65 + thin[i]! * 0.35);
    data[i * 4 + 3] = byte(coarse[i]! * 2.4);
  }
  return (painted = data);
}

export function rippleTexture(): DataTexture {
  const texture = new DataTexture(rippleData(), RIPPLE_SIDE, RIPPLE_SIDE, RGBAFormat, UnsignedByteType);
  texture.wrapS = texture.wrapT = RepeatWrapping;
  texture.magFilter = LinearFilter;
  texture.minFilter = LinearMipmapLinearFilter;
  texture.generateMipmaps = true;
  texture.needsUpdate = true;
  return texture;
}
