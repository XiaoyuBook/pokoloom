import type {
  ControllerClient,
  ControllerState,
  ControlMode,
  HeldInput,
  ReleaseReport,
  StopResult,
} from "./client.ts";

export const STOP_TIMEOUT_MS = 3000;

export type StopView =
  | { readonly phase: "pending" }
  | {
      readonly phase: "done";
      readonly cause: ReleaseReport["cause"];
      /** 为 null 表示急停时设备还没有打开过，没有发送过任何按键。 */
      readonly result: StopResult | null;
      readonly holdsOnLinkLoss?: boolean | undefined;
      /** 说的就是此刻的 `ControllerState.release`。急停调用自己的结果，或后来又有了别的报告时为 false。 */
      readonly reported: boolean;
    };
type StopOutcome = Extract<StopView, { phase: "done" }>;
const SEVERITY = { firmwareProcessed: 1, hostWritten: 2, unconfirmed: 3 };
const severity = ({ result }: StopOutcome) => (result === null ? 0 : SEVERITY[result]);
const saysSame = (a: StopOutcome, b: StopOutcome | null) =>
  a.cause === b?.cause && a.result === b.result && a.holdsOnLinkLoss === b.holdsOnLinkLoss;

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
  /** 急停过。急停之后才发起的连接连上时解除，见 `#onState`。 */
  #stopped = false;
  #stopping: Promise<StopResult | null> | null = null;
  /** 最近一次急停是对哪一代发出的。 */
  #stoppedIn = 0;
  /** 急停之前发起的连接还没有结束。它迟些连上，不算重新连接。 */
  #stale = false;
  /** 有几个连接请求还没有答复。 */
  #connects = 0;
  /** 急停以来最坏的结果。后来的回执不能追认之前没有确认的，所以只升不降。 */
  #outcome: StopOutcome | null = null;
  /** 急停、断开和销毁的次数，用来发现重新连接途中的取消。 */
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
      // 更早的请求还没有答复时，分不清之后是谁连上的，不能算重新连接。
      if (this.#connects === 0) this.#stale = false;
      this.#connects++;
      try {
        await this.#client.connect(mode);
      } finally {
        this.#connects--;
        this.#forgetStale();
      }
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
    const { connection, generation, device } = this.#controller;
    this.#stopped = true;
    this.#stale = this.#connects > 0 || connection === "connecting" || connection === "connected";
    if (this.#stopping) return this.#stopping;
    this.#stoppedIn = generation;
    // 现在就记下：等到时限时连接可能已经没了，而断线后会一直按着的设备要警告得更重。
    const holdsOnLinkLoss = device?.capabilities.holdsOnLinkLoss;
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
        if (this.#stopped) this.#record({ phase: "done", cause: "emergencyStop", result, holdsOnLinkLoss, reported: false });
        this.#stopLate();
        this.#emit();
        return result;
      });
    this.#emit();
    return this.#stopping;
  }

  dispose(): void {
    this.#ends++;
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
    const changed = state.device?.name !== this.#controller.device?.name;
    this.#controller = state;
    this.#forgetStale();
    const { connection, generation } = state;
    if (connection === "stopped") {
      // 也可能是在另一个窗口里，或用键盘急停的。
      this.#stopped = true;
      this.#record(this.#report() ?? { phase: "done", cause: "emergencyStop", result: null, reported: false });
    } else if (connection === "disconnected" && changed) {
      // 换了设备，上一台的急停结果就不再显示。
      this.#clearStop();
    } else if (connection === "connected" && generation !== this.#generation) {
      this.#generation = generation;
      if (!this.#stale) {
        this.#clearStop();
        this.#failed = false;
      }
    }
    this.#stopLate();
    this.#emit();
  }

  /** 急停之前发起的连接都结束了，以后再连上的就是重新连接，包括在另一个窗口里连的。 */
  #forgetStale(): void {
    const { connection } = this.#controller;
    if (this.#connects === 0 && (connection === "disconnected" || connection === "stopped")) this.#stale = false;
  }

  /** 急停没能拦住的连接现在才连上，再停一次。每一代最多一次。 */
  #stopLate(): void {
    const { connection, generation } = this.#controller;
    const late = this.#stopped && connection === "connected" && generation !== this.#stoppedIn;
    if (late && !this.#stopping) void this.emergencyStop();
  }

  #clearStop(): void {
    this.#stopped = false;
    this.#stale = false;
    this.#outcome = null;
  }

  #record(outcome: StopOutcome): void {
    const worse = this.#outcome === null ? 1 : severity(outcome) - severity(this.#outcome);
    // 一样坏时以后端的报告为准，它还说明了是哪种断开。
    if (worse > 0 || (worse === 0 && outcome.reported)) this.#outcome = outcome;
  }

  /** 后端对这次断开的报告。 */
  #report(): StopOutcome | null {
    const { generation, release } = this.#controller;
    if (release?.generation !== generation) return null;
    const { cause, result, holdsOnLinkLoss } = release;
    return { phase: "done", cause, result, holdsOnLinkLoss, reported: true };
  }

  #buildView(): SessionView {
    const { connection, operating, occupied } = this.#controller;
    return {
      controller: this.#controller,
      ready: connection === "connected" && !operating && !occupied && !this.#stopped && this.#stopping === null,
      stop: this.#stopView(),
      failed: this.#failed,
    };
  }

  #stopView(): StopView | null {
    if (this.#stopping) return { phase: "pending" };
    const report = this.#report();
    if (!this.#stopped) return this.#controller.connection === "disconnected" ? report : null;
    // 接着连第二块开发板时又急停：最坏的还是第一块的，后端的报告已经是第二块的了。
    const outcome = this.#outcome;
    return outcome && { ...outcome, reported: outcome.reported && saysSame(outcome, report) };
  }

  #emit(): void {
    this.#view = this.#buildView();
    for (const listener of this.#listeners) listener();
  }
}
