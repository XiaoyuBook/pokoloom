/** 按需取的东西：每个键只取一次，取到后通知，同一帧里取到的合并成一次。 */
export class Arrivals<T> {
  readonly #onChange: (keys: ReadonlySet<string>) => void;
  #read: ((key: string) => Promise<T | null>) | null = null;
  /** 还没取到或取不到时为 null。 */
  readonly #known = new Map<string, T | null>();
  #arrived = new Set<string>();
  #request = 0;

  constructor(onChange: (keys: ReadonlySet<string>) => void) {
    this.#onChange = onChange;
  }

  /** 换来源。原来的全部作废，还在路上的也不再使用。 */
  use(read: ((key: string) => Promise<T | null>) | null): void {
    this.#read = read;
    this.#known.clear();
    this.#arrived.clear();
    cancelAnimationFrame(this.#request);
    this.#request = 0;
  }

  /** 已经取到的结果。第一次问到时开始取。 */
  get(key: string): T | null {
    const read = this.#read;
    if (!read) return null;
    const known = this.#known.get(key);
    if (known !== undefined) return known;
    this.#known.set(key, null);
    void read(key).then((value) => {
      if (value === null || this.#read !== read) return;
      this.#known.set(key, value);
      this.#arrived.add(key);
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
