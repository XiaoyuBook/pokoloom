/** 按需读取图标：只读正在显示的，同时读取的数量和留在内存里的数量都有上限。 */

import { type AssetPackSource, PackError, messageOf } from "./assetPack";
import { type Pixels, dominantColor } from "./iconColor";
import type { IconPackManifest } from "./iconPack";

export const ICON_LIMITS = {
  /** 全局同时读取的文件数（跨页面、跨素材包共享）。 */
  active: 6,
  /** 已经不在画面上、留着以便往回滚的图标数。 */
  idle: 200,
  /** 已经不在画面上、记住“缺图/不可用”的条目上限，防止海量缺图包无限增长。 */
  missing: 400,
  bytes: 2 * 1024 * 1024,
  side: 1024,
  /** 同一个图标连续没读到时，最多读几次。 */
  attempts: 3,
} as const;

export type IconState =
  | { readonly status: "loading" }
  | { readonly status: "ready"; readonly url: string }
  /** `reason` 说明图标为什么不能用；素材包里本来就没有时为 null。 */
  | { readonly status: "missing"; readonly reason: string | null };

const LOADING: IconState = { status: "loading" };

interface Entry {
  state: IconState;
  readonly users: Set<{ notify: () => void }>;
}
interface ColorJob {
  /** 已经试过几次。 */
  tries: number;
  readonly assetKey: string;
  readonly done: (color: string | null) => void;
}

interface PoolStore {
  takeIcon(): (() => Promise<void>) | null;
  takeColor(): (() => Promise<void>) | null;
}

/** 跨页面、跨素材包共享的读取并发限流器：旧在途读取真正结束后才归还名额。 */
class ReadPool {
  #active = 0;
  readonly #stores = new Set<PoolStore>();

  touch(store: PoolStore): void {
    this.#stores.delete(store);
    this.#stores.add(store);
    this.pump();
  }

  remove(store: PoolStore): void {
    this.#stores.delete(store);
  }

  pump(): void {
    while (this.#active < ICON_LIMITS.active) {
      const task = this.#next();
      if (!task) return;
      this.#active++;
      void task().finally(() => {
        this.#active--;
        this.pump();
      });
    }
  }

  #next(): (() => Promise<void>) | null {
    const ordered = [...this.#stores].reverse();
    for (const store of ordered) {
      const task = store.takeIcon();
      if (task) return task;
    }
    for (const store of ordered) {
      const task = store.takeColor();
      if (task) return task;
    }
    return null;
  }
}

const SHARED_POOL = new ReadPool();

export class IconStore {
  readonly name: string;
  readonly #source: AssetPackSource;
  readonly #manifest: IconPackManifest;
  readonly #decode: (blob: Blob) => Promise<Pixels>;
  readonly #entries = new Map<string, Entry>();
  /** 离屏但留在内存里的已读图标，按最久未用排序。 */
  readonly #idleReady = new Set<string>();
  /** 离屏的不可用/缺图负缓存，按最久未用排序。 */
  readonly #idleMissing = new Set<string>();
  /** 等待读取的图标。后来的先读：快速滚动时，最后停下的位置最先显示。 */
  readonly #waiting: string[] = [];
  /** 一时没读到的图标各连续失败了几次。 */
  readonly #failures = new Map<string, number>();
  readonly #colors = new Map<string, Promise<string | null>>();
  readonly #colorJobs: ColorJob[] = [];
  readonly #slot: PoolStore = {
    takeIcon: () => {
      const assetKey = this.#waiting.pop();
      return assetKey === undefined ? null : () => this.#readIcon(assetKey);
    },
    takeColor: () => {
      const job = this.#colorJobs.shift();
      return job === undefined ? null : () => this.#readColor(job);
    },
  };
  #disposed = false;

  constructor(source: AssetPackSource, manifest: IconPackManifest, decode = decodePixels) {
    this.name = manifest.name;
    this.#source = source;
    this.#manifest = manifest;
    this.#decode = decode;
  }

  /** 开始使用一个图标，状态变化时调用 `notify`。不再显示时必须调用返回的函数。 */
  acquire(assetKey: string, notify: () => void): () => void {
    if (this.#disposed) return () => {};
    const user = { notify };
    let entry = this.#entries.get(assetKey);
    if (!entry) {
      entry = { state: LOADING, users: new Set() };
      this.#entries.set(assetKey, entry);
      this.#waiting.push(assetKey);
    }
    this.#idleReady.delete(assetKey);
    this.#idleMissing.delete(assetKey);
    entry.users.add(user);
    SHARED_POOL.touch(this.#slot);
    return () => {
      if (!entry.users.delete(user) || entry.users.size > 0 || this.#disposed) return;
      const queued = this.#waiting.indexOf(assetKey);
      if (queued >= 0) {
        // 还没开始读就滚走了，不必再读。
        this.#waiting.splice(queued, 1);
        this.#entries.delete(assetKey);
        return;
      }
      // 只是一时没读到的不留结果，下次显示时再读；一直显示着的不会自己反复读。
      if (this.#retryable(assetKey, entry)) {
        this.#entries.delete(assetKey);
        return;
      }
      this.#trackIdle(assetKey, entry);
    };
  }

  peek(assetKey: string): IconState {
    return this.#entries.get(assetKey)?.state ?? LOADING;
  }

  /** 浏览器解不开这张图时调用，改用默认外观。 */
  reject(assetKey: string, url: string): void {
    const entry = this.#entries.get(assetKey);
    if (entry?.state.status !== "ready" || entry.state.url !== url) return;
    URL.revokeObjectURL(url);
    this.#idleReady.delete(assetKey);
    this.#settle(entry, { status: "missing", reason: DAMAGED });
    if (entry.users.size === 0) this.#trackIdle(assetKey, entry);
  }

  /** 图标的主色。没有图标或图标不能用时为 null。排在正在显示的图标之后读取。 */
  color(assetKey: string): Promise<string | null> {
    if (this.#disposed) return Promise.resolve(null);
    let color = this.#colors.get(assetKey);
    if (!color) {
      color = new Promise((done) => this.#colorJobs.push({ assetKey, done, tries: 0 }));
      this.#colors.set(assetKey, color);
      SHARED_POOL.touch(this.#slot);
    }
    return color;
  }

  /** 换素材包或离开页面时调用。之后读完的内容直接丢弃。 */
  dispose(): void {
    this.#disposed = true;
    SHARED_POOL.remove(this.#slot);
    for (const { state } of this.#entries.values()) {
      if (state.status === "ready") URL.revokeObjectURL(state.url);
    }
    this.#entries.clear();
    this.#idleReady.clear();
    this.#idleMissing.clear();
    this.#waiting.length = 0;
    for (const job of this.#colorJobs.splice(0)) job.done(null);
    this.#colors.clear();
  }

  async #readIcon(assetKey: string): Promise<void> {
    const entry = this.#entries.get(assetKey);
    if (!entry || this.#disposed) return;
    let state: IconState;
    try {
      const blob = await this.#read(assetKey);
      if (this.#disposed) return;
      state = blob
        ? { status: "ready", url: URL.createObjectURL(blob) }
        : { status: "missing", reason: null };
      this.#failures.delete(assetKey);
    } catch (error) {
      if (this.#disposed) return;
      if (isPassing(error)) {
        this.#failures.set(assetKey, (this.#failures.get(assetKey) ?? 0) + 1);
      } else {
        this.#failures.delete(assetKey);
      }
      state = { status: "missing", reason: messageOf(error) };
    }
    this.#settle(entry, state);
    if (entry.users.size === 0) {
      // 读到一半就移出画面的，没有别处会再来清理。
      if (this.#retryable(assetKey, entry)) this.#entries.delete(assetKey);
      else this.#trackIdle(assetKey, entry);
    }
  }

  #retryable(assetKey: string, { state }: Entry): boolean {
    const failures = this.#failures.get(assetKey) ?? 0;
    return state.status === "missing" && failures > 0 && failures < ICON_LIMITS.attempts;
  }

  async #readColor(job: ColorJob): Promise<void> {
    const { assetKey, done } = job;
    try {
      const blob = await this.#read(assetKey);
      if (!blob || this.#disposed) {
        done(null);
        return;
      }
      const pixels = await this.#decode(blob);
      done(this.#disposed ? null : dominantColor(pixels));
    } catch (error) {
      if (isPassing(error) && ++job.tries < ICON_LIMITS.attempts && !this.#disposed) {
        this.#colorJobs.push(job);
      } else {
        done(null);
      }
    }
  }

  async #read(assetKey: string): Promise<Blob | null> {
    const path = this.#manifest.iconPath(assetKey);
    const blob =
      path === null ? null : await this.#source.read(path, { maxBytes: ICON_LIMITS.bytes });
    if (!blob) return null;
    await checkPng(blob);
    return blob.slice(0, blob.size, "image/png");
  }

  #settle(entry: Entry, state: IconState): void {
    entry.state = state;
    for (const user of [...entry.users]) user.notify();
  }

  /** 将离屏条目纳入有界 LRU，并按 O(1) 淘汰最久未用项。 */
  #trackIdle(assetKey: string, { state }: Entry): void {
    if (state.status === "ready") {
      this.#idleMissing.delete(assetKey);
      this.#idleReady.delete(assetKey);
      this.#idleReady.add(assetKey);
      while (this.#idleReady.size > ICON_LIMITS.idle) {
        const oldest = this.#idleReady.values().next().value!;
        this.#idleReady.delete(oldest);
        const evicted = this.#entries.get(oldest);
        if (evicted?.state.status === "ready") URL.revokeObjectURL(evicted.state.url);
        this.#entries.delete(oldest);
      }
    } else if (state.status === "missing") {
      this.#idleReady.delete(assetKey);
      this.#idleMissing.delete(assetKey);
      this.#idleMissing.add(assetKey);
      while (this.#idleMissing.size > ICON_LIMITS.missing) {
        const oldest = this.#idleMissing.values().next().value!;
        this.#idleMissing.delete(oldest);
        this.#entries.delete(oldest);
      }
    }
  }
}

/** 图标本身的问题都是 `PackError`，再读也一样；其余是这一次没有读到。 */
const isPassing = (error: unknown) => !(error instanceof PackError);

const DAMAGED = "图标损坏，无法解码";
const PNG = [0x89504e47, 0x0d0a1a0a] as const;

/** 解码前先看文件头：很小的文件也能声明巨大的尺寸，解码时会占满内存。 */
async function checkPng(blob: Blob): Promise<void> {
  if (blob.size > ICON_LIMITS.bytes) throw new PackError("图标文件过大");
  const head = new DataView(await blob.slice(0, 24).arrayBuffer());
  if (head.byteLength < 24 || head.getUint32(0) !== PNG[0] || head.getUint32(4) !== PNG[1]) {
    throw new PackError(DAMAGED);
  }
  const [width, height] = [head.getUint32(16), head.getUint32(20)];
  if (width === 0 || height === 0) throw new PackError(DAMAGED);
  if (Math.max(width, height) > ICON_LIMITS.side) {
    throw new PackError(`图标边长不能超过 ${ICON_LIMITS.side} 像素`);
  }
}

/** 取色不需要更多细节，大图先缩小。 */
const SAMPLE_SIDE = 128;

async function decodePixels(blob: Blob): Promise<Pixels> {
  const image = await createImageBitmap(blob).catch(() => {
    throw new PackError(DAMAGED);
  });
  try {
    const scale = Math.min(1, SAMPLE_SIDE / Math.max(image.width, image.height));
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.round(image.width * scale));
    canvas.height = Math.max(1, Math.round(image.height * scale));
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context) throw new PackError("无法读取图标颜色");
    context.drawImage(image, 0, 0, canvas.width, canvas.height);
    return context.getImageData(0, 0, canvas.width, canvas.height);
  } finally {
    image.close();
  }
}
