import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { CaptureView, SourceGroup } from "./types";

export interface CaptureFrame {
  readonly seq: number;
  /** 离开后端时画面已有多旧，毫秒。只用来判断是不是旧画面，不是端到端延迟。 */
  readonly age: number;
  readonly width: number;
  readonly height: number;
  readonly jpeg: Blob;
}
export interface CaptureState {
  /** 浏览器里没有后端。 */
  readonly available: boolean;
  readonly view: CaptureView;
  /** 没有列过来源时为 null。 */
  readonly groups: readonly SourceGroup[] | null;
  readonly listing: boolean;
  /** 界面上看到的画面是不是最新的。还没有画出来过，或没有在采集时为 null。 */
  readonly picture: "fresh" | "stale" | null;
  /** 命令没有执行成功的错误码。 */
  readonly problem: string | null;
}

/** 画面有多连贯。 */
export interface CaptureRate {
  readonly fps: number;
  /** 最近一秒里，相邻两帧到达的最长间隔，毫秒。 */
  readonly gap: number;
}

const IDLE: CaptureView = { version: -1, generation: 0, phase: "idle", source: null, error: null, unreleased: false };
const HEADER = 16;

/** 采集线程正在工作，可以取画面。 */
export const isCapturing = ({ phase }: CaptureView): boolean =>
  phase === "opening" || phase === "waiting" || phase === "live" || phase === "stalled";

/** 采集通道。从不自动打开设备；窗口标题和设备名只留在来源列表里。 */
export class CaptureController {
  readonly #listeners = new Set<() => void>();
  readonly #watchers = new Set<() => void>();
  #rate: CaptureRate | null = null;
  #state: CaptureState = {
    available: isTauri(),
    view: IDLE,
    groups: null,
    listing: false,
    picture: null,
    problem: null,
  };

  constructor() {
    if (this.#state.available) void this.#connect();
  }

  readonly getState = (): CaptureState => this.#state;
  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };

  /** 只列出名称，不打开设备。 */
  async refresh(): Promise<void> {
    if (this.#state.listing) return;
    this.#set({ listing: true, problem: null });
    try {
      this.#set({ groups: await invoke<SourceGroup[]>("capture_sources") });
    } catch (error) {
      this.#fail("没能列出画面来源", error);
    }
    this.#set({ listing: false });
  }

  async start(source: number): Promise<void> {
    this.#set({ problem: null });
    try {
      this.#receive(await invoke<CaptureView>("capture_start", { source }));
    } catch (error) {
      this.#fail("没能开始采集", error);
    }
  }

  async stop(): Promise<void> {
    try {
      await invoke("capture_stop");
    } catch (error) {
      this.#fail("没能停止采集", error);
    }
  }

  /** 显示画面的地方报告它看到的情况：后端正常时，也可能卡在传输或显示上。 */
  readonly report = (picture: CaptureState["picture"]): void => {
    if (picture !== this.#state.picture) this.#set({ picture });
  };

  /** 没有实时画面时为 null。一秒要变几次，所以和上面的状态分开，只有写着它的地方才跟着更新。 */
  readonly getRate = (): CaptureRate | null => this.#rate;
  readonly subscribeRate = (listener: () => void): (() => void) => {
    this.#watchers.add(listener);
    return () => this.#watchers.delete(listener);
  };
  readonly measure = (rate: CaptureRate | null): void => {
    if (rate?.fps === this.#rate?.fps && rate?.gap === this.#rate?.gap) return;
    this.#rate = rate;
    for (const listener of this.#watchers) listener();
  };

  /** 取比 `after` 新的最新一帧。暂时没有时返回 null。 */
  async frame(generation: number, after: number, edge: number): Promise<CaptureFrame | null> {
    const data = await invoke<ArrayBuffer>("capture_frame", { generation, after, edge });
    if (data.byteLength <= HEADER) return null;
    const head = new DataView(data, 0, HEADER);
    const field = (index: number) => head.getUint32(index * 4, true);
    const jpeg = new Blob([new Uint8Array(data, HEADER)], { type: "image/jpeg" });
    return { seq: field(0), age: field(1), width: field(2), height: field(3), jpeg };
  }

  async #connect(): Promise<void> {
    try {
      // 先订阅再取状态，中间的变化不会漏掉。
      await listen<CaptureView>("capture", (event) => this.#receive(event.payload));
      this.#receive(await invoke<CaptureView>("capture_state"));
    } catch (error) {
      this.#fail("采集通道没有响应", error);
    }
  }

  #receive(view: CaptureView): void {
    if (view.version > this.#state.view.version) this.#set({ view });
  }

  #fail(what: string, error: unknown): void {
    console.error(what, error);
    const known = error === "source_outdated" || error === "closing";
    this.#set({ problem: known ? error : "capture_internal" });
  }

  #set(patch: Partial<CaptureState>): void {
    this.#state = { ...this.#state, ...patch };
    for (const listener of this.#listeners) listener();
  }
}
