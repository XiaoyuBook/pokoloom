import {
  Color,
  DataArrayTexture,
  DataTexture,
  LinearFilter,
  LinearMipmapLinearFilter,
  NearestFilter,
  RGBAFormat,
  RedIntegerFormat,
  RepeatWrapping,
  SRGBColorSpace,
  UnsignedByteType,
  UnsignedIntType,
} from "three";
import { type IconStore, type Terrain, cubeFaces, dominantColor } from "../../core";
import { SKIN_SIDE } from "../Skins";

/** 列表展开成二维贴图时每行放多少个。与着色器一致。 */
export const ROW = 2048;
const LAYER = SKIN_SIDE * SKIN_SIDE * 4;

/**
 * 地形上每格方块的贴图，取自素材包的方块图标。
 * 没有素材包、不知道是什么方块、或图标不能用时，地面仍用默认画法。
 */
export class GroundSkins {
  readonly uniforms;
  readonly #keys: readonly string[];
  /** 换素材包后，上一包还没读完的结果作废。 */
  #turn = 0;

  constructor({ blocks }: Terrain) {
    this.#keys = blocks?.keys ?? [];
    this.uniforms = {
      skinned: { value: 0 },
      blockStart: { value: list(blocks?.start ?? new Uint32Array(1)) },
      blockCells: { value: list(blocks?.cells ?? new Uint8Array(1)) },
      groundSkins: { value: layers(new Uint8Array(4), 1, 1) },
      /** 每层贴图的平均色，排成一行。远处一格只有几个像素，用它就够了。 */
      skinTones: { value: tones(new Uint8Array(4)) },
    };
  }

  /** 换素材包。图标全部读完后一次换上，再调用 `onReady`。 */
  async use(icons: IconStore | null, onReady: () => void): Promise<void> {
    const turn = ++this.#turn;
    this.uniforms.skinned.value = 0;
    if (!icons || this.#keys.length === 0) return;
    const data = new Uint8Array(this.#keys.length * 2 * LAYER);
    let found = false;
    await Promise.all(
      this.#keys.map(async (key, i) => {
        const pixels = await icons.pixels(key);
        if (!pixels || turn !== this.#turn) return;
        const faces = cubeFaces(pixels, SKIN_SIDE);
        // 图标画的不是整块方块（柱子、草堆等）时，只取主色。
        const color = faces ? null : dominantColor(pixels);
        if (faces) {
          data.set(even(faces.side, false), i * 2 * LAYER);
          data.set(even(faces.top, true), (i * 2 + 1) * LAYER);
        } else if (color !== null) {
          const hex = new Color(color).getHex(SRGBColorSpace);
          const rgba = [hex >> 16, (hex >> 8) & 255, hex & 255, 255];
          for (let at = i * 2 * LAYER; at < (i + 1) * 2 * LAYER; at++) data[at] = rgba[at % 4]!;
        } else return;
        found = true;
      }),
    );
    if (turn !== this.#turn || !found) return;
    this.uniforms.groundSkins.value.dispose();
    this.uniforms.groundSkins.value = layers(data, SKIN_SIDE, this.#keys.length * 2);
    this.uniforms.skinTones.value.dispose();
    this.uniforms.skinTones.value = tones(averages(data, this.#keys.length * 2));
    this.uniforms.skinned.value = 1;
    onReady();
  }

  dispose(): void {
    this.#turn++;
    const { blockStart, blockCells, groundSkins, skinTones } = this.uniforms;
    for (const { value } of [blockStart, blockCells, groundSkins, skinTones]) value.dispose();
  }
}

/** 每层贴图的平均色。整层透明（没有图标）的那一层也透明。 */
export function averages(data: Uint8Array, count: number): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(count * 4);
  for (let layer = 0; layer < count; layer++) {
    const sum = [0, 0, 0, 0];
    for (let i = layer * LAYER; i < (layer + 1) * LAYER; i += 4) {
      const a = data[i + 3]!;
      // 贴图存的是 sRGB，平均要在线性空间里做，否则偏暗。
      for (let k = 0; k < 3; k++) sum[k]! += (data[i + k]! / 255) ** 2.2 * a;
      sum[3]! += a;
    }
    if (sum[3] === 0) continue;
    for (let k = 0; k < 3; k++) out[layer * 4 + k] = Math.round((sum[k]! / sum[3]!) ** (1 / 2.2) * 255);
    out[layer * 4 + 3] = Math.round(sum[3]! / (LAYER / 4));
  }
  return out;
}

function tones(data: Uint8Array<ArrayBuffer>): DataTexture {
  const texture = new DataTexture(data, data.length / 4, 1, RGBAFormat, UnsignedByteType);
  texture.colorSpace = SRGBColorSpace;
  texture.minFilter = texture.magFilter = NearestFilter;
  texture.needsUpdate = true;
  return texture;
}

/**
 * 抹平图标上从一边到另一边的明暗，否则铺开后每格都看得出边。只去掉缓慢的变化，砖缝和笔触不动。
 * 侧面上下本来就不一样（草皮垂边），只抹平左右。
 */
export function even(face: Uint8ClampedArray, both: boolean): Uint8ClampedArray {
  const side = Math.sqrt(face.length / 4);
  const out = face.slice();
  const t = (i: number) => ((i + 0.5) / side) * 2 - 1;
  // 互相正交的一次和二次变化。
  const waves = [(x: number) => x, (x: number) => (3 * x * x - 1) / 2];
  const sums = [3, 5];
  for (let k = 0; k < 3; k++) {
    let mean = 0;
    for (let i = k; i < face.length; i += 4) mean += face[i]!;
    mean /= side * side;
    const fit = (along: (i: number) => number) =>
      waves.map((wave, n) => {
        let sum = 0;
        for (let i = 0; i < side * side; i++) sum += face[i * 4 + k]! * wave(t(along(i)));
        return (sum * sums[n]!) / (side * side);
      });
    const across = fit((i) => i % side);
    const down = both ? fit((i) => Math.floor(i / side)) : [0, 0];
    for (let i = 0; i < side * side; i++) {
      const [x, y] = [t(i % side), t(Math.floor(i / side))];
      const slope = waves.reduce((sum, wave, n) => sum + across[n]! * wave(x) + down[n]! * wave(y), 0);
      out[i * 4 + k] = (face[i * 4 + k]! * mean) / Math.max(mean * 0.4, mean + slope) || 0;
    }
  }
  return out;
}

function list(values: Uint32Array | Uint8Array): DataTexture {
  const height = Math.max(1, Math.ceil(values.length / ROW));
  const wide = values instanceof Uint32Array;
  const data = wide ? new Uint32Array(ROW * height) : new Uint8Array(ROW * height);
  data.set(values);
  const type = wide ? UnsignedIntType : UnsignedByteType;
  const texture = new DataTexture(data as never, ROW, height, RedIntegerFormat, type);
  texture.internalFormat = wide ? "R32UI" : "R8UI";
  texture.minFilter = texture.magFilter = NearestFilter;
  texture.unpackAlignment = 1;
  texture.needsUpdate = true;
  return texture;
}

function layers(data: Uint8Array<ArrayBuffer>, side: number, depth: number): DataArrayTexture {
  const texture = new DataArrayTexture(data, side, side, depth);
  texture.format = RGBAFormat;
  texture.colorSpace = SRGBColorSpace;
  texture.wrapS = texture.wrapT = RepeatWrapping;
  texture.magFilter = LinearFilter;
  texture.minFilter = LinearMipmapLinearFilter;
  texture.generateMipmaps = true;
  texture.needsUpdate = true;
  return texture;
}

/**
 * 按格子取贴图。返回的不透明度为 0 时用默认画法。需要先声明地面图 `groundMap`。
 * `groundKey` 查出这一格是什么方块，`groundSkin` 取贴图，`groundTone` 只取平均色。
 */
export const GROUND_SKIN_FRAGMENT = /* glsl */ `
  uniform float skinned;
  uniform highp usampler2D blockStart;
  uniform highp usampler2D blockCells;
  uniform highp sampler2DArray groundSkins;
  uniform highp sampler2D skinTones;
  uint listed(highp usampler2D list, uint at) {
    return texelFetch(list, ivec2(int(at % ${ROW}u), int(at / ${ROW}u)), 0).r;
  }
  /** block 是格子坐标，top 是这一列的高度，topKey 是地面图里记的最上面一格。返回编号，0 为不知道。 */
  uint groundKey(vec3 block, float top, float topKey) {
    if (skinned < 0.5) return 0u;
    // 插值来的高度差一点点就不是整数，直接取整会错一层，墙上出现雪花。
    uint down = uint(max(0.0, floor(top - block.y - 0.5)));
    // 最上面一格最常见，地面图里已经有了，不用再查两次表。
    if (down == 0u) return uint(topKey + 0.5);
    ivec2 size = textureSize(groundMap, 0);
    ivec2 column = ivec2(floor(block.xz + 0.5));
    if (column.x < 0 || column.y < 0 || column.x >= size.x || column.y >= size.y) return 0u;
    uint i = uint(column.y * size.x + column.x);
    uint from = listed(blockStart, i), to = listed(blockStart, i + 1u);
    if (from == to) return 0u;
    return listed(blockCells, min(from + down, to - 1u));
  }
  /** dx、dy 是 at 在屏幕两个方向上的变化，要在分支之前取好。 */
  vec4 groundSkin(uint key, vec2 at, vec2 dx, vec2 dy, bool flatTop) {
    if (key == 0u) return vec4(0.0);
    float layer = float(key - 1u) * 2.0 + (flatTop ? 1.0 : 0.0);
    // 相邻两格互为镜像，接缝两边颜色一致。侧面上下有别，只左右镜像。外圈是图标的描边，裁掉。
    vec2 mirrored = 1.0 - abs(mod(at, 2.0) - 1.0);
    vec2 uv = vec2(mirrored.x, flatTop ? mirrored.y : fract(at.y));
    return textureGrad(groundSkins, vec3(0.04 + 0.92 * uv, layer), dx, dy);
  }
  vec4 groundTone(uint key, bool flatTop) {
    if (key == 0u) return vec4(0.0);
    return texelFetch(skinTones, ivec2(int(key - 1u) * 2 + (flatTop ? 1 : 0), 0), 0);
  }
`;
