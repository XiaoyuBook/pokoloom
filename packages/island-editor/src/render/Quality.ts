import type { WebGLRenderer } from "three";

export interface Tier {
  /** 每个 CSS 像素画几个像素。 */
  readonly ratio: number;
  readonly shadows: number;
  /** 水、云和草木会不会动。 */
  readonly lively: boolean;
  /** 方块等大尺寸盒体是否保留圆角倒角（108 面）；关闭时改用 12 面方块。 */
  readonly bevel: boolean;
}

const TIERS: readonly Tier[] = [
  { ratio: 2, shadows: 4096, lively: true, bevel: true },
  { ratio: 1.5, shadows: 4096, lively: true, bevel: true },
  { ratio: 1, shadows: 2048, lively: true, bevel: false },
  { ratio: 1, shadows: 2048, lively: false, bevel: false },
  { ratio: 0.75, shadows: 1024, lively: false, bevel: false },
];
/** 动画累计这么久看一次，单位为秒。帧数太少时多等几帧。 */
const WINDOW = 1.5;
const FEWEST = 10;
/** 超过这个间隔算跟不上。省电时系统会限制在每秒 30 帧，那不算。 */
const SLOW = 1 / 28;
/** 顺畅了这么久，试着升回一档。 */
const RETRY = 15;

/**
 * 画质：动起来跟不上就降一档，之后一直顺畅再升回去。
 * 升上去又跟不上，说明这台机器就到这里，不再试，免得来回跳。
 */
export class Quality {
  #level: number;
  /** 最高能用到哪一档。 */
  #best: number;
  /** 现在这一档是试着升上来的。 */
  #trying = false;
  #frames = 0;
  #late = 0;
  #spent = 0;
  #smooth = 0;

  constructor(software: boolean) {
    this.#level = this.#best = software ? TIERS.length - 1 : 0;
  }
  get tier(): Tier {
    return TIERS[this.#level]!;
  }

  /** 动画连续进行时，记下这一帧与上一帧的间隔。需要换档时返回 true。 */
  note(interval: number): boolean {
    this.#frames++;
    this.#spent += interval;
    if (interval > SLOW) this.#late++;
    if (this.#spent < WINDOW || this.#frames < FEWEST) return false;
    // 看多数帧。编译着色器、载入素材包时卡几下不算。
    const behind = this.#late * 2 > this.#frames;
    this.#smooth = behind ? 0 : this.#smooth + this.#spent;
    this.#frames = this.#late = this.#spent = 0;
    if (behind && this.#level < TIERS.length - 1) {
      this.#level++;
      if (this.#trying) this.#best = this.#level;
      this.#trying = false;
      return true;
    }
    if (this.#smooth < RETRY || this.#level === this.#best) return false;
    this.#level--;
    this.#trying = true;
    this.#smooth = 0;
    return true;
  }
}

/** 没有显卡加速，由处理器模拟绘制。 */
export function isSoftware(renderer: WebGLRenderer): boolean {
  const gl = renderer.getContext();
  const info = gl.getExtension("WEBGL_debug_renderer_info");
  const name = String(gl.getParameter(info ? info.UNMASKED_RENDERER_WEBGL : gl.RENDERER));
  return /swiftshader|llvmpipe|software|basic render/i.test(name);
}
