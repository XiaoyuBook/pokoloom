/** 画面用到的图标主色。只管取色的先后和时效，怎样上色由画面决定。 */

/** 取色的来源，见 `IconStore`。 */
export interface ColorSource {
  color(assetKey: string): Promise<string | null>;
}

export class IconColors {
  readonly #onChange: (assetKeys: ReadonlySet<string>) => void;
  #source: ColorSource | null = null;
  /** 还没取到或取不到时为 null。 */
  readonly #colors = new Map<string, string | null>();
  #arrived = new Set<string>();
  #request = 0;

  /** 颜色取到后调用 `onChange`，同一帧里取到的合并成一次。 */
  constructor(onChange: (assetKeys: ReadonlySet<string>) => void) {
    this.#onChange = onChange;
  }

  /** 换素材包。原来的颜色全部作废，还在路上的也不再使用。 */
  use(source: ColorSource | null): void {
    this.#source = source;
    this.#colors.clear();
    this.#arrived.clear();
    cancelAnimationFrame(this.#request);
    this.#request = 0;
  }

  /** 已经取到的主色。第一次问到时开始取，每种物件只取一次。 */
  get(assetKey: string): string | null {
    const source = this.#source;
    if (!source) return null;
    const known = this.#colors.get(assetKey);
    if (known !== undefined) return known;
    this.#colors.set(assetKey, null);
    void source.color(assetKey).then((color) => {
      if (color === null || this.#source !== source) return;
      this.#colors.set(assetKey, color);
      this.#arrived.add(assetKey);
      this.#request ||= requestAnimationFrame(() => {
        this.#request = 0;
        const arrived = this.#arrived;
        this.#arrived = new Set();
        this.#onChange(arrived);
      });
    });
    return null;
  }
}
