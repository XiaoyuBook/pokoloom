import {
  HEARTBEAT_MS,
  type ControllerButton,
  type ControllerClient,
  type ControllerState,
  type ControlMode,
  type StickSide,
  type StopResult,
  type SubmitResult,
} from "./client.ts";
import {
  InputHub,
  isNeutral,
  type InputBody,
  type Lock,
  type SourceId,
  type StickDirection,
} from "./input-hub.ts";

const TICK_MS = 50;
const FRAME_MS = 16;
const MAX_CONTINUOUS_IN_FLIGHT = 8;
export const SUBMIT_TIMEOUT_MS = 1000;
export const STOP_TIMEOUT_MS = 3000;
export const DEFAULT_LOCK_MS = 2 * 60_000;

export type SessionNotice = "submitFailed" | "busy" | "commandFailed";

export type StopView =
  | { readonly phase: "pending" }
  | {
      readonly phase: "done";
      readonly cause: "emergencyStop" | "disconnect" | "linkLost";
      readonly result: StopResult;
    };

export interface SessionView {
  readonly controller: ControllerState;
  /** 此刻提交给后端的输入。 */
  readonly input: InputBody;
  readonly locks: readonly Lock[];
  readonly lockMode: boolean;
  /** 能否接受新的输入。 */
  readonly ready: boolean;
  /** 前端已松开，但后端还没确认收到。 */
  readonly releasePending: boolean;
  readonly stop: StopView | null;
  readonly notice: SessionNotice | null;
}

/**
 * 把输入合并与 `ControllerClient` 接起来：编号、续发、失败处理和急停。
 *
 * 由宿主在应用级别创建一次，不随页面切换销毁。界面卸载只会松开未锁定的按键。
 */
export class GamepadSession {
  readonly #client: ControllerClient;
  readonly #hub = new InputHub();
  readonly #listeners = new Set<() => void>();
  readonly #unsubscribe: () => void;
  #controller: ControllerState;
  /** 正在使用的连接代数；没有可用连接时为 null。 */
  #generation: number | null = null;
  #seq = 0;
  #acceptedSeq = 0;
  #inFlight = new Map<number, number>();
  #lastBody = "";
  #lastSentAt = 0;
  /** 须被后端接受的中立快照序号。未确认前不接受新输入。 */
  #neutralSeq: number | null = null;
  /** 本代已请求急停。之后只允许提交中立状态。 */
  #stopRequested = false;
  #stopping: Promise<StopResult> | null = null;
  #localStop: StopResult | null = null;
  #lockMode = false;
  #lockDurationMs = DEFAULT_LOCK_MS;
  #notice: SessionNotice | null = null;
  #ticker: ReturnType<typeof setInterval> | undefined;
  #frame: ReturnType<typeof setTimeout> | undefined;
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

  // ---- 输入 ----

  /** 按下一个键。已锁定的键再按一次解除锁定；锁定模式下按键改为锁定。 */
  press(source: SourceId, button: ControllerButton): void {
    if (!this.#begin()) return;
    const now = performance.now();
    if (this.#hub.locks(now).some((lock) => lock.button === button)) this.#hub.unlock(button);
    else if (this.#lockMode) this.#hub.lock(button, this.#lockDurationMs, now);
    else this.#hub.press(source, button);
    this.#changed();
  }

  startStick(source: SourceId, side: StickSide, x: number, y: number): void {
    if (!this.#begin()) return;
    this.#hub.startStick(source, side, x, y);
    this.#changed();
  }

  moveStick(source: SourceId, x: number, y: number): void {
    this.#hub.moveStick(source, x, y);
    this.#changedContinuously();
  }

  pressStick(source: SourceId, side: StickSide, direction: StickDirection): void {
    if (!this.#begin()) return;
    this.#hub.pressStick(source, side, direction);
    this.#changed();
  }

  startPointer(source: SourceId): void {
    if (this.#controller.mode === "pointer" && this.#begin()) this.#hub.startPointer(source);
  }

  movePointer(source: SourceId, dx: number, dy: number): void {
    this.#hub.movePointer(source, dx, dy);
    this.#changedContinuously();
  }

  release(source: SourceId): void {
    this.#hub.release(source);
    this.#changed();
  }

  unlock(button: ControllerButton): void {
    this.#hub.unlock(button);
    this.#changed();
  }

  /** 失焦、页面隐藏、界面卸载时调用。不影响连接和锁定。 */
  releaseMomentary(): void {
    this.#hub.releaseMomentary();
    this.#changed();
  }

  /** 松开全部按键，包括锁定的。 */
  releaseAll(): void {
    this.#hub.clear();
    this.#lockMode = false;
    this.#changed();
  }

  setLockMode(on: boolean): void {
    this.#lockMode = on && this.#ready();
    this.#emit();
  }

  /** 只影响之后的锁定。超过 `MAX_LOCK_MS` 时按上限处理。 */
  setLockDuration(durationMs: number): void {
    this.#lockDurationMs = durationMs;
  }

  // ---- 连接 ----

  /** 连接，或以新模式重新连接。从不抛出异常，失败记入 `notice`。 */
  connect(mode: ControlMode): Promise<void> {
    if (this.#controller.connection === "connecting" || this.#stopping) return Promise.resolve();
    this.releaseAll();
    return this.#command(async () => {
      if (this.#controller.connection === "connected") await this.#client.disconnect();
      await this.#client.connect(mode);
    });
  }

  disconnect(): Promise<void> {
    this.releaseAll();
    return this.#command(() => this.#client.disconnect());
  }

  /** 从不抛出异常。后端报错或超时一律算无法确认。 */
  emergencyStop(): Promise<StopResult> {
    if (this.#stopping) return this.#stopping;
    const { generation } = this.#controller;
    this.#hub.clear();
    this.#lockMode = false;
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
        if (this.#controller.generation === generation) this.#localStop = result;
        this.#emit();
        return result;
      });
    // 中立快照随后发出，即使急停没到达后端也能松键；失败时照常重发。
    this.#changed();
    return this.#stopping;
  }

  /** 应用退出时调用。 */
  dispose(): void {
    this.releaseAll();
    this.#unsubscribe();
    this.#stopTimers();
    this.#generation = null;
    this.#listeners.clear();
  }

  // ---- 内部 ----

  async #command(run: () => Promise<void>): Promise<void> {
    this.#notice = null;
    try {
      await run();
    } catch {
      this.#notice = "commandFailed";
    }
    this.#emit();
  }

  /** 准备接受一次新的按下。返回 false 时必须忽略这次输入。 */
  #begin(): boolean {
    if (!this.#ready()) return false;
    this.#notice = null;
    return true;
  }

  #ready(): boolean {
    return this.#generation !== null && !this.#stopRequested && this.#neutralSeq === null;
  }

  #onState(): void {
    const state = this.#client.getState();
    this.#controller = state;
    if (state.connection !== "connected") {
      if (this.#generation !== null) this.#endConnection();
    } else if (state.generation !== this.#generation) {
      this.#endConnection();
      this.#generation = state.generation;
      this.#seq = this.#acceptedSeq = state.lastSeq;
      this.#stopRequested = false;
      this.#localStop = null;
      this.#notice = null;
      this.#hub.reset(state.device?.capabilities.buttons ?? []);
      this.#ticker = setInterval(() => this.#tick(), TICK_MS);
      // 界面重新载入时后端可能还留着旧输入，先用中立状态覆盖。
      this.#requireNeutral();
    }
    this.#emit();
  }

  #endConnection(): void {
    this.#hub.clear();
    this.#lockMode = false;
    this.#generation = null;
    this.#neutralSeq = null;
    this.#inFlight.clear();
    this.#stopTimers();
  }

  #stopTimers(): void {
    clearInterval(this.#ticker);
    clearTimeout(this.#frame);
    this.#frame = undefined;
  }

  #requireNeutral(): void {
    if (this.#generation === null) return;
    this.#hub.clear();
    this.#lockMode = false;
    this.#neutralSeq = this.#seq + 1;
    this.#send(true);
  }

  #changed(): void {
    if (this.#generation !== null) this.#send(false);
    this.#emit();
  }

  /** 摇杆和位移按帧合并；按键变化总是立即提交，避免短按被合并掉。 */
  #changedContinuously(): void {
    if (this.#generation === null) return;
    this.#frame ??= setTimeout(() => {
      this.#frame = undefined;
      if (this.#inFlight.size < MAX_CONTINUOUS_IN_FLIGHT) this.#changed();
    }, FRAME_MS);
  }

  #tick(): void {
    const now = performance.now();
    const [oldest] = this.#inFlight.values();
    if (oldest !== undefined && now - oldest >= SUBMIT_TIMEOUT_MS) {
      this.#inFlight.clear();
      this.#fail();
      return;
    }
    const heartbeatDue = now - this.#lastSentAt >= HEARTBEAT_MS;
    if (this.#neutralSeq !== null) {
      if (heartbeatDue && this.#inFlight.size === 0) this.#send(true);
      return;
    }
    const locksBefore = this.#view.locks.length;
    this.#send(heartbeatDue && !isNeutral(this.#hub.snapshot(now)));
    if (this.#hub.locks(now).length !== locksBefore) this.#emit();
  }

  #send(force: boolean): void {
    const generation = this.#generation;
    if (generation === null) return;
    const now = performance.now();
    const body = this.#hub.snapshot(now);
    const key = JSON.stringify([body.buttons, body.locks.map((lock) => lock.id), body.sticks, body.pointer]);
    if (!force && key === this.#lastBody) return;
    this.#lastBody = key;
    this.#lastSentAt = now;
    const seq = ++this.#seq;
    this.#inFlight.set(seq, now);
    (async () => this.#client.submit({ generation, seq, ...body }))().then(
      (result) => this.#onResult(generation, seq, result),
      () => this.#onError(generation, seq),
    );
  }

  #onResult(generation: number, seq: number, result: SubmitResult): void {
    if (generation !== this.#generation || !this.#inFlight.delete(seq)) return;
    if (result.status === "accepted") {
      this.#acceptedSeq = Math.max(this.#acceptedSeq, seq);
      if (this.#neutralSeq !== null && this.#acceptedSeq >= this.#neutralSeq) {
        this.#neutralSeq = null;
        this.#emit();
      }
      return;
    }
    if (result.reason === "stale") {
      // 乱序到达时，更新的快照会覆盖它，不必处理。
      if (!this.#superseded(seq)) this.#fail();
      return;
    }
    // 后端保证拒绝后手动输入为中立，不必重发。
    this.#hub.clear();
    this.#lockMode = false;
    this.#neutralSeq = null;
    if (result.reason === "busy") this.#notice = "busy";
    this.#emit();
  }

  #onError(generation: number, seq: number): void {
    if (generation !== this.#generation || !this.#inFlight.delete(seq)) return;
    if (seq > this.#acceptedSeq) this.#fail();
  }

  #superseded(seq: number): boolean {
    return seq < this.#acceptedSeq || [...this.#inFlight.keys()].some((other) => other > seq);
  }

  /** 后端状态不明：清空输入，由 `#tick` 重发中立快照直到被接受。 */
  #fail(): void {
    this.#hub.clear();
    this.#lockMode = false;
    this.#notice = "submitFailed";
    this.#seq = Math.max(this.#seq, this.#client.getState().lastSeq);
    this.#neutralSeq = this.#seq + 1;
    this.#emit();
  }

  #buildView(): SessionView {
    const now = performance.now();
    return {
      controller: this.#controller,
      input: this.#hub.snapshot(now),
      locks: this.#hub.locks(now),
      lockMode: this.#lockMode,
      ready: this.#ready(),
      releasePending: this.#neutralSeq !== null,
      stop: this.#stopView(),
      notice: this.#notice,
    };
  }

  #stopView(): StopView | null {
    if (this.#stopping) return { phase: "pending" };
    const { connection, release } = this.#controller;
    if (connection === "connecting") return null;
    if (connection !== "connected" && release?.generation === this.#controller.generation) {
      return { phase: "done", cause: release.cause, result: release.result };
    }
    return this.#localStop
      ? { phase: "done", cause: "emergencyStop", result: this.#localStop }
      : null;
  }

  #emit(): void {
    this.#view = this.#buildView();
    for (const listener of this.#listeners) listener();
  }
}
