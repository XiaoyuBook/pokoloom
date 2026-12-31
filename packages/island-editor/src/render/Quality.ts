import type { WebGLRenderer } from "three";

export type TierName = "ultra" | "high" | "medium" | "low" | "lowest";
/** 画质怎么定：按这台电脑画得快慢自己调，或者固定在某一档。 */
export type QualityChoice = "auto" | TierName;

export interface Tier {
  readonly name: TierName;
  /** 每个 CSS 像素画几个像素。 */
  readonly ratio: number;
  /** 画面停下后补画一张更清晰的，每个 CSS 像素画几个像素。 */
  readonly still: number;
  /** 阴影贴图的边长。0 为不用阴影贴图，影子查按列算好的影子图，镜头怎么动都不用重画。 */
  readonly shadows: number;
  /** 水、云和草木会不会动。 */
  readonly lively: boolean;
  /** 方块等大尺寸盒体是否保留圆角倒角（108 面）；关闭时改用 12 面方块。 */
  readonly bevel: boolean;
  /**
   * 镜头在动时水画得多细：0 只有水色和岸边的白边，1 加上水纹和浪，2 再加水底的光网和闪光。
   * 停下后补的那一张不赶时间，总是画到最细。
   */
  readonly water: 0 | 1 | 2;
  /** 镜头在动时，一格不到这么多像素的地面按平均色画，不取贴图。 */
  readonly lean: number;
}

const TIERS: readonly Tier[] = [
  { name: "ultra", ratio: 2, still: 2, shadows: 4096, lively: true, bevel: true, water: 2, lean: 3.2 },
  { name: "high", ratio: 1.5, still: 1.5, shadows: 4096, lively: true, bevel: true, water: 2, lean: 3.2 },
  { name: "medium", ratio: 1, still: 1, shadows: 2048, lively: true, bevel: false, water: 2, lean: 4 },
  { name: "low", ratio: 1, still: 1.5, shadows: 0, lively: false, bevel: false, water: 1, lean: 6 },
  { name: "lowest", ratio: 0.75, still: 1.5, shadows: 0, lively: false, bevel: false, water: 0, lean: 8 },
];
/** 可以选的，从自动到最低。 */
export const QUALITY_CHOICES: readonly QualityChoice[] = ["auto", ...TIERS.map((t) => t.name)];
export const QUALITY_LABEL: Readonly<Record<QualityChoice, string>> = {
  auto: "自动",
  ultra: "极高",
  high: "高",
  medium: "中",
  low: "低",
  lowest: "最低",
};
export const isQualityChoice = (value: unknown): value is QualityChoice =>
  QUALITY_CHOICES.includes(value as QualityChoice);

/** 动画累计这么久看一次，单位为秒。帧数太少时多等几帧。 */
const WINDOW = 1.5;
const FEWEST = 10;
/** 超过这个间隔算跟不上。省电时系统会限制在每秒 30 帧，那不算。 */
const SLOW = 1 / 28;
/** 顺畅了这么久，试着升回一档。 */
const RETRY = 15;

/**
 * 画质。自动时：动起来跟不上就降一档，之后一直顺畅再升回去；
 * 升上去又跟不上，说明这台机器就到这里，不再试，免得来回跳。
 * 也可以固定在某一档，那时不管画得快慢都不变。
 */
export class Quality {
  #level: number;
  /** 最高能用到哪一档。 */
  #best: number;
  /** 固定在哪一档，null 为自动。 */
  #pinned: number | null = null;
  /** 现在这一档是试着升上来的。 */
  #trying = false;
  #frames = 0;
  #late = 0;
  #spent = 0;
  #smooth = 0;

  /** 没有显卡加速时，自动从最低一档开始，也不往上试：处理器还要留给别的程序。 */
  constructor(software: boolean, choice: QualityChoice = "auto") {
    this.#level = this.#best = software ? TIERS.length - 1 : 0;
    this.choose(choice);
  }
  get tier(): Tier {
    return TIERS[this.#pinned ?? this.#level]!;
  }
  get choice(): QualityChoice {
    return this.#pinned === null ? "auto" : TIERS[this.#pinned]!.name;
  }

  /** 固定在某一档，或者交回自动（接着用自动调到的那一档）。实际用的档位变了时返回 true。 */
  choose(choice: QualityChoice): boolean {
    const before = this.tier;
    const index = TIERS.findIndex((t) => t.name === choice);
    this.#pinned = index < 0 ? null : index;
    // 固定期间量到的不作数。
    this.#frames = this.#late = this.#spent = this.#smooth = 0;
    return this.tier !== before;
  }

  /** 动画连续进行时，记下这一帧与上一帧的间隔。需要换档时返回 true。 */
  note(interval: number): boolean {
    if (this.#pinned !== null) return false;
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
