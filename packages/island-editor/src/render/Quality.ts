import type { WebGLRenderer } from "three";

export interface Tier {
  /** 每个 CSS 像素画几个像素。 */
  readonly ratio: number;
  readonly shadows: number;
  /** 水、云和草木会不会动。 */
  readonly lively: boolean;
}

const TIERS: readonly Tier[] = [
  { ratio: 2, shadows: 4096, lively: true },
  { ratio: 1.5, shadows: 4096, lively: true },
  { ratio: 1, shadows: 2048, lively: true },
  { ratio: 1, shadows: 2048, lively: false },
  { ratio: 0.75, shadows: 1024, lively: false },
];
/** 连续这么多帧的平均耗时超过上限时降一档，单位为秒。 */
const WINDOW = 45;
const SLOW = 1 / 32;

/** 画质：连续操作时跟不上就逐档降低，不自动升回去，避免来回跳。 */
export class Quality {
  #level: number;
  #frames = 0;
  #spent = 0;

  constructor(software: boolean) {
    this.#level = software ? TIERS.length - 1 : 0;
  }
  get tier(): Tier {
    return TIERS[this.#level]!;
  }

  /** 记下连续两帧的间隔。需要换档时返回 true。 */
  note(interval: number): boolean {
    this.#frames++;
    this.#spent += interval;
    if (this.#frames < WINDOW) return false;
    const slow = this.#spent / this.#frames > SLOW;
    this.pause();
    if (!slow || this.#level === TIERS.length - 1) return false;
    this.#level++;
    return true;
  }
  /** 画面停下来过，之前的统计作废。 */
  pause(): void {
    this.#frames = this.#spent = 0;
  }
}

/** 没有显卡加速，由处理器模拟绘制。 */
export function isSoftware(renderer: WebGLRenderer): boolean {
  const gl = renderer.getContext();
  const info = gl.getExtension("WEBGL_debug_renderer_info");
  const name = String(gl.getParameter(info ? info.UNMASKED_RENDERER_WEBGL : gl.RENDERER));
  return /swiftshader|llvmpipe|software|basic render/i.test(name);
}
