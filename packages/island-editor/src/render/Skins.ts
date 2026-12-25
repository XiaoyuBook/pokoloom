import {
  DataArrayTexture,
  LinearFilter,
  LinearMipmapLinearFilter,
  RGBAFormat,
  RepeatWrapping,
  SRGBColorSpace,
} from "three";

/** 每层贴图的边长。 */
export const SKIN_SIDE = 96;
const FIRST = 16;
/** 最多用多少层，再多就太占显存。显卡支持的层数更少时以显卡为准。 */
const MOST = 512;
const LAYER_BYTES = SKIN_SIDE * SKIN_SIDE * 4;

/**
 * 从图标里取来的贴图，合在一张多层贴图里，不同方块因此可以一起绘制。
 * 随用随加，满了以后不再接受，物件改用纯色。
 */
export class Skins {
  /** 着色器里的 uniform。扩容时换成新的贴图对象。 */
  readonly texture: { value: DataArrayTexture };
  readonly #most: number;
  #used = 0;

  /** `supported` 是显卡支持的层数。 */
  constructor(supported = MOST) {
    this.#most = Math.min(MOST, supported);
    this.texture = { value: create(FIRST) };
  }

  /** 连续存放几层，返回第一层的编号，放不下时返回 null。 */
  add(layers: readonly ArrayLike<number>[]): number | null {
    const first = this.#used;
    const needed = first + layers.length;
    if (needed > this.#most) return null;
    let { value } = this.texture;
    if (needed > value.image.depth) {
      const bigger = create(Math.min(this.#most, value.image.depth * 2));
      (bigger.image.data as Uint8Array).set(value.image.data as Uint8Array);
      value.dispose();
      value = this.texture.value = bigger;
    }
    layers.forEach((pixels, i) => {
      (value.image.data as Uint8Array).set(pixels, (first + i) * LAYER_BYTES);
    });
    value.needsUpdate = true;
    this.#used = needed;
    return first;
  }
  /** 换素材包时清空，层号从头用起。 */
  clear(): void {
    this.#used = 0;
  }
  dispose(): void {
    this.texture.value.dispose();
  }
}

function create(depth: number): DataArrayTexture {
  const data = new Uint8Array(LAYER_BYTES * depth);
  const texture = new DataArrayTexture(data, SKIN_SIDE, SKIN_SIDE, depth);
  texture.format = RGBAFormat;
  texture.colorSpace = SRGBColorSpace;
  texture.wrapS = texture.wrapT = RepeatWrapping;
  texture.magFilter = LinearFilter;
  texture.minFilter = LinearMipmapLinearFilter;
  texture.generateMipmaps = true;
  texture.anisotropy = 4;
  texture.needsUpdate = true;
  return texture;
}
