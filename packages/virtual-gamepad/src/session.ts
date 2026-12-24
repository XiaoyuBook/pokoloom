import type {
  ControllerClient,
  ControllerState,
  ControlMode,
  HeldInput,
  StopResult,
} from "./client.ts";

export const STOP_TIMEOUT_MS = 3000;

export type StopView =
  | { readonly phase: "pending" }
  | {
      readonly phase: "done";
      readonly cause: "emergencyStop" | "disconnect" | "linkLost";
      /** 为 null 表示急停时设备还没有打开过，没有发送过任何按键。 */
      readonly result: StopResult | null;
      readonly holdsOnLinkLoss?: boolean | undefined;
    };

export interface SessionView {
  readonly controller: ControllerState;
  /** 已连接，而且没有急停、设备操作或自动施工。 */
  readonly ready: boolean;
  readonly stop: StopView | null;
  /** 上一次操作没有完成。 */
  readonly failed: boolean;
}

/**
 * 一台设备的连接、模式和急停。每个窗口在启动时创建一次，不随页面切换销毁。
 *
 * 按键不经过这里：后端直接把电脑的键盘和鼠标交给设备，界面卡住也能松开。
 */
export class GamepadSession {
  readonly #client: ControllerClient;
  readonly #listeners = new Set<() => void>();
  readonly #unsubscribe: () => void;
  #controller: ControllerState;
  /** 已处理过的连接代数，用来识别新连接。 */
  #generation = 0;
  /** 本代已请求急停，须重新连接。 */
  #stopRequested = false;
  #stopping: Promise<StopResult | null> | null = null;
  /** 后端没有给出报告时，急停调用自己的结果。 */
  #localStop: Extract<StopView, { phase: "done" }> | null = null;
  /** 用户按过几次急停或断开，用来发现重新连接途中的取消。 */
  #ends = 0;
  #failed = false;
  #view: SessionView;

  constructor(client: ControllerClient) {
    this.#client = client;
    this.#controller = client.getState();
    this.#view = this.#buildView();
    this.#unsubscribe = client.subscribe(() => this.#onState());
    this.#onState();
  }

  readonly getView = (): SessionView => this.#view;

  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };

  readonly getHeld = (): HeldInput | null => this.#client.getHeld();

  readonly subscribeHeld = (listener: () => void): (() => void) => this.#client.subscribeHeld(listener);

  /** 重新建立连接。从不抛出异常，失败记入 `failed`。 */
  connect(mode: ControlMode): Promise<void> {
    if (this.#controller.connection === "connecting" || this.#stopping) return Promise.resolve();
    const ends = this.#ends;
    return this.#command(async () => {
      if (this.#controller.connection === "connected") await this.#client.disconnect();
      // 等待断开期间又按了急停或断开，就不再连上。
      if (ends !== this.#ends) return;
      await this.#client.connect(mode);
    });
  }

  /** 保持连接切换模式。 */
  setMode(mode: ControlMode): Promise<void> {
    if (!this.#view.ready || mode === this.#controller.mode) return Promise.resolve();
    return this.#command(() => this.#client.setMode(mode));
  }

  disconnect(): Promise<void> {
    this.#ends++;
    return this.#command(() => this.#client.disconnect());
  }

  /** 从不抛出异常。后端报错或超时一律算无法确认。 */
  emergencyStop(): Promise<StopResult | null> {
    this.#ends++;
    if (this.#stopping) return this.#stopping;
    const { generation, device } = this.#controller;
    // 现在就记下：等到时限时连接可能已经没了，而断线后会一直按着的设备要警告得更重。
    const holdsOnLinkLoss = device?.capabilities.holdsOnLinkLoss;
    this.#stopRequested = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const request = (async () => this.#client.emergencyStop())();
    const timeout = new Promise<StopResult>((resolve) => {
      timer = setTimeout(() => resolve("unconfirmed"), STOP_TIMEOUT_MS);
    });
    this.#stopping = Promise.race([request, timeout])
      .catch((): StopResult => "unconfirmed")
      .then((result) => {
        clearTimeout(timer);
        this.#stopping = null;
        if (this.#controller.generation === generation) {
          this.#localStop = { phase: "done", cause: "emergencyStop", result, holdsOnLinkLoss };
        }
        this.#emit();
        return result;
      });
    this.#emit();
    return this.#stopping;
  }

  dispose(): void {
    this.#unsubscribe();
    this.#listeners.clear();
  }

  // ---- 内部 ----

  async #command(run: () => Promise<void>): Promise<void> {
    this.#failed = false;
    try {
      await run();
    } catch {
      this.#failed = true;
    }
    this.#emit();
  }

  #onState(): void {
    const state = this.#client.getState();
    // 换了设备，上一台的急停结果就不再显示。
    const changed = state.device?.name !== this.#controller.device?.name;
    if (changed && state.connection === "disconnected") this.#localStop = null;
    this.#controller = state;
    if (state.connection === "connected" && state.generation !== this.#generation) {
      this.#generation = state.generation;
      this.#stopRequested = false;
      this.#localStop = null;
      this.#failed = false;
    }
    this.#emit();
  }

  #buildView(): SessionView {
    const { connection, operating, occupied } = this.#controller;
    return {
      controller: this.#controller,
      ready: connection === "connected" && !operating && !occupied && !this.#stopRequested,
      stop: this.#stopView(),
      failed: this.#failed,
    };
  }

  #stopView(): StopView | null {
    if (this.#stopping) return { phase: "pending" };
    const { connection, release } = this.#controller;
    if (connection === "connecting") return null;
    if (connection !== "connected" && release?.generation === this.#controller.generation) {
      const { cause, result, holdsOnLinkLoss } = release;
      return { phase: "done", cause, result, holdsOnLinkLoss };
    }
    return this.#localStop;
  }

  #emit(): void {
    this.#view = this.#buildView();
    for (const listener of this.#listeners) listener();
  }
}
