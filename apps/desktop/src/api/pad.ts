import { PAD_SIZES, parseSettings, toConfig } from "@pokoloom/virtual-gamepad";
import type { Grab, PadClient, PadSettings, PadSize, PadState } from "@pokoloom/virtual-gamepad";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { PadView } from "./types";

/** 键位、指针速度和大小，由主窗口保存。悬浮窗只从这里读大小。 */
const SETTINGS_KEY = "pokoloom.pad";
/** 用户把悬浮窗拖到了哪里，由悬浮窗自己保存。没拖过就没有，每次都弹在主窗口的「手柄」按钮上面。 */
const PLACE_KEY = "pokoloom.pad.place";

function read(key: string): unknown {
  try {
    return JSON.parse(localStorage.getItem(key) ?? "null");
  } catch {
    return null;
  }
}
function write(key: string, value: unknown): void {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // 存不下时只在本次运行中生效。
  }
}
const savedSettings = (): PadSettings => parseSettings(read(SETTINGS_KEY));
export const savedSize = (): PadSize => savedSettings().size;
/** 悬浮窗左上角在屏幕上的位置。 */
type Place = readonly [x: number, y: number];
function savedPlace(): readonly number[] | null {
  const at = read(PLACE_KEY);
  return Array.isArray(at) && at.length === 2 && at.every(Number.isInteger) ? at : null;
}

/** 失败的原因会出现在后端推送的状态里，或者只影响这一次操作。 */
function quietly(work: Promise<unknown>): void {
  work.catch((error: unknown) => console.error("悬浮手柄的操作没有完成", error));
}

export interface PadPanelState extends Omit<PadState, "moved"> {
  /** 浏览器里没有后端。 */
  readonly available: boolean;
  readonly settings: PadSettings;
  readonly opening: boolean;
  /** 上一次操作没有成功的错误码。 */
  readonly problem: string | null;
}

/** 主窗口用：打开和关闭悬浮手柄，保存键位和大小。 */
export class PadController {
  readonly #listeners = new Set<() => void>();
  #version = -1;
  #state: PadPanelState = {
    available: isTauri(),
    settings: savedSettings(),
    open: false,
    grab: "paused",
    notice: null,
    stopping: false,
    opening: false,
    problem: null,
  };

  constructor() {
    if (this.#state.available) quietly(this.#start());
  }

  readonly getState = (): PadPanelState => this.#state;
  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };

  /** 打开后立即接管键盘。 */
  async open(): Promise<void> {
    if (this.#state.opening) return;
    const { settings } = this.#state;
    this.#set({ opening: true, problem: null });
    const size = PAD_SIZES[settings.size];
    await this.#attempt(invoke("pad_open", { config: toConfig(settings), size, place: savedPlace() }));
    this.#set({ opening: false });
  }

  close(): void {
    quietly(invoke("pad_close"));
  }

  /** 只在用户明确要求时调用。 */
  enter(grab: Grab): void {
    quietly(invoke("pad_enter", { grab }));
  }

  /** 要在主窗口里用键盘了：打字，或等用户按下新的键位。已经暂停时也要说，后端可能马上要自动接管。 */
  typing(): void {
    if (this.#state.open) quietly(invoke("pad_pause", { notice: "typing" }));
  }

  /** 保存，并立即用到已经打开的悬浮窗上。 */
  change(settings: PadSettings): void {
    const { available, settings: before } = this.#state;
    this.#set({ settings });
    write(SETTINGS_KEY, settings);
    if (!available) return;
    void this.#attempt(invoke("pad_configure", { config: toConfig(settings) }));
    if (settings.size !== before.size) {
      quietly(invoke("pad_place", { size: PAD_SIZES[settings.size], reset: savedPlace() === null }));
    }
  }

  async #start(): Promise<void> {
    // 先订阅再取状态，中间的变化不会漏掉。
    await listen<PadView>("pad", (event) => this.#receive(event.payload));
    this.#receive(await invoke<PadView>("pad_state"));
  }

  /** 鼠标归主机时每秒推送几十次，只关心下面这几项的变化。 */
  #receive({ version, open, grab, notice, stopping }: PadView): void {
    if (version <= this.#version) return;
    this.#version = version;
    const next = { open, grab, notice, stopping };
    const now = this.#state;
    if (Object.entries(next).some(([key, value]) => now[key as keyof typeof next] !== value)) this.#set(next);
  }

  async #attempt(work: Promise<unknown>): Promise<void> {
    try {
      await work;
      this.#set({ problem: null });
    } catch (error) {
      this.#set({ problem: String(error) });
    }
  }

  #set(patch: Partial<PadPanelState>): void {
    this.#state = { ...this.#state, ...patch };
    for (const listener of this.#listeners) listener();
  }
}

/** 悬浮窗用：显示后端推送的状态，转达用户的手势。 */
export class PadOverlay implements PadClient {
  readonly #listeners = new Set<() => void>();
  #view: PadView = {
    version: -1,
    open: false,
    grab: "paused",
    notice: null,
    stopping: false,
    moved: { x: 0, y: 0 },
    beat: 0,
  };
  #started = false;
  #dragging: Promise<unknown> = Promise.resolve();
  /** 有一次移动还没执行。执行时才取光标的位置，所以排一次就够了。 */
  #waiting = false;
  /** 右键放回去过几次。放回去之前发出的移动回来晚了，不能又把位置记上。 */
  #resets = 0;

  readonly getState = (): PadState => this.#view;
  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };

  /** 悬浮窗已经画出来了。刚打开时，后端从这里开始接管键盘。 */
  start(): void {
    if (this.#started) return;
    this.#started = true;
    quietly(this.#start());
  }
  async #start(): Promise<void> {
    await listen<PadView>("pad", (event) => this.#receive(event.payload));
    const view = await invoke<PadView>("pad_ready");
    this.#receive(view);
    // 载入期间已经关闭，窗口不该留着。
    if (!view.open) this.close();
  }

  #receive(view: PadView): void {
    if (view.version <= this.#view.version) return;
    if (view.beat !== this.#view.beat) quietly(invoke("pad_alive"));
    this.#view = view;
    for (const listener of this.#listeners) listener();
  }

  enter(grab: Grab): void {
    quietly(invoke("pad_enter", { grab }));
  }
  /**
   * 只记用户拖到的地方：后端每挪一次，回答挪到了哪里。窗口自己挪的（主窗口动了给急停让位、
   * 换大小被屏幕边顶回来）不经过这里，所以不听窗口的移动事件。
   */
  drag(start: boolean): void {
    if (this.#waiting && !start) return;
    this.#waiting = !start;
    const resets = this.#resets;
    this.#dragging = this.#dragging.then(async () => {
      if (!start) this.#waiting = false;
      try {
        const at = await invoke<Place | null>("pad_drag", { start });
        if (at && resets === this.#resets) write(PLACE_KEY, at);
      } catch {
        // 这一次没挪成，后面照样拖得动。
      }
    });
  }
  reset(): void {
    this.#resets += 1;
    write(PLACE_KEY, null);
    quietly(invoke("pad_place", { size: PAD_SIZES[savedSize()], reset: true }));
  }
  close(): void {
    quietly(invoke("pad_close"));
  }
  showMain(): void {
    quietly(invoke("show_main"));
  }
}
