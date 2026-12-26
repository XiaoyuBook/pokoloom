/** 按需读取图标：只读正在显示的，同时读取的数量和留在内存里的数量都有上限。 */

import { type AssetPackSource, PackError, messageOf } from "./assetPack";
import { type Pixels, dominantColor } from "./iconColor";
import type { IconPackManifest } from "./iconPack";

export const ICON_LIMITS = {
  /** 同时读取的文件数。 */
  active: 6,
  /** 已经不在画面上、留着以便往回滚的图标数。 */
  idle: 200,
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

export class IconStore {
  readonly name: string;
  readonly #source: AssetPackSource;
  readonly #manifest: IconPackManifest;
  readonly #decode: (blob: Blob) => Promise<Pixels>;
  /** 按最近使用排序，最久没用的在前。 */
  readonly #entries = new Map<string, Entry>();
  /** 等待读取的图标。后来的先读：快速滚动时，最后停下的位置最先显示。 */
  readonly #waiting: string[] = [];
  /** 一时没读到的图标各连续失败了几次。 */
  readonly #failures = new Map<string, number>();
  readonly #colors = new Map<string, Promise<string | null>>();
  readonly #colorJobs: ColorJob[] = [];
  #active = 0;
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
    if (entry) {
      this.#entries.delete(assetKey);
    } else {
      entry = { state: LOADING, users: new Set() };
      this.#waiting.push(assetKey);
    }
    this.#entries.set(assetKey, entry);
    entry.users.add(user);
    this.#pump();
    return () => {
      if (!entry.users.delete(user) || entry.users.size > 0 || this.#disposed) return;
      const queued = this.#waiting.indexOf(assetKey);
      if (queued >= 0) {
        // 还没开始读就滚走了，不必再读。
        this.#waiting.splice(queued, 1);
        this.#entries.delete(assetKey);
        return;
      }
      this.#entries.delete(assetKey);
      // 只是一时没读到的不留结果，下次显示时再读；一直显示着的不会自己反复读。
      if (this.#retryable(assetKey, entry)) return;
      this.#entries.set(assetKey, entry);
      this.#trim();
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
    this.#settle(entry, { status: "missing", reason: DAMAGED });
  }

  /** 图标的主色。没有图标或图标不能用时为 null。排在正在显示的图标之后读取。 */
  color(assetKey: string): Promise<string | null> {
    if (this.#disposed) return Promise.resolve(null);
    let color = this.#colors.get(assetKey);
    if (!color) {
      color = new Promise((done) => this.#colorJobs.push({ assetKey, done, tries: 0 }));
      this.#colors.set(assetKey, color);
      this.#pump();
    }
    return color;
  }

  /** 换素材包或离开页面时调用。之后读完的内容直接丢弃。 */
  dispose(): void {
    this.#disposed = true;
    for (const { state } of this.#entries.values()) {
      if (state.status === "ready") URL.revokeObjectURL(state.url);
    }
    this.#entries.clear();
    this.#waiting.length = 0;
    for (const job of this.#colorJobs.splice(0)) job.done(null);
    this.#colors.clear();
  }

  #pump(): void {
    while (this.#active < ICON_LIMITS.active) {
      const assetKey = this.#waiting.pop();
      const job = assetKey === undefined ? this.#colorJobs.shift() : undefined;
      if (assetKey === undefined && !job) return;
      this.#active++;
      void (job ? this.#readColor(job) : this.#readIcon(assetKey!)).finally(() => {
        this.#active--;
        this.#pump();
      });
    }
  }

  async #readIcon(assetKey: string): Promise<void> {
    const entry = this.#entries.get(assetKey)!;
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
    // 读到一半就移出画面的，没有别处会再来清理。
    if (entry.users.size === 0 && this.#retryable(assetKey, entry)) this.#entries.delete(assetKey);
    this.#trim();
  }

  #retryable(assetKey: string, { state }: Entry): boolean {
    const failures = this.#failures.get(assetKey) ?? 0;
    return state.status === "missing" && failures > 0 && failures < ICON_LIMITS.attempts;
  }

  async #readColor(job: ColorJob): Promise<void> {
    const { assetKey, done } = job;
    try {
      const blob = await this.#read(assetKey);
      done(blob && !this.#disposed ? dominantColor(await this.#decode(blob)) : null);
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
    const blob = path === null ? null : await this.#source.read(path);
    if (!blob) return null;
    await checkPng(blob);
    return blob.slice(0, blob.size, "image/png");
  }

  #settle(entry: Entry, state: IconState): void {
    entry.state = state;
    for (const user of [...entry.users]) user.notify();
  }

  /** 不在显示的图标超过上限时，从最久没用的开始释放。 */
  #trim(): void {
    const idle = [...this.#entries].filter(
      ([, { state, users }]) => users.size === 0 && state.status === "ready",
    );
    for (const [assetKey, { state }] of idle.slice(
      0,
      Math.max(0, idle.length - ICON_LIMITS.idle),
    )) {
      if (state.status === "ready") URL.revokeObjectURL(state.url);
      this.#entries.delete(assetKey);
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
