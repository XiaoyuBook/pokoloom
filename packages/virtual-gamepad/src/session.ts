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

function moreSevere(a: StopResult | null, b: StopResult): StopResult {
  const severity = { firmwareProcessed: 1, hostWritten: 2, unconfirmed: 3 };
  return a && severity[a] > severity[b] ? a : b;
}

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
  /** 本地输入，不表示设备或游戏已收到。 */
  readonly input: InputBody;
  readonly locks: readonly Lock[];
  readonly lockMode: boolean;
  /** 能否接受新的输入。 */
  readonly ready: boolean;
  /** 已清除本地输入，正在等待控制端接收中立快照。 */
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
  #lastGeneration = 0;
  #intent = 0;
  #pendingRecovery: { intent: number; generation: number } | null = null;
  #seq = 0;
  #acceptedSeq = 0;
  #inFlight = new Map<number, { at: number; neutral: boolean }>();
  #lastSentPointer = { x: 0, y: 0 };
  #lastBody = "";
  #lastSentAt = 0;
  /** 须被后端接受的中立快照序号。未确认前不接受新输入。 */
  #neutralSeq: number | null = null;
  /** 急停跨代生效，只有显式重连成功且该代中立已接受才能解除。 */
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
    if (!this.#ready()) return;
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
    if (!this.#ready()) return;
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
    this.#clearInput();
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
    const intent = this.#newIntent();
    const wasStopped = this.#stopRequested;
    this.releaseAll();
    return this.#command(intent, async () => {
      if (this.#controller.connection === "connected") {
        await this.#client.disconnect();
        if (intent !== this.#intent) return;
      }
      const baseGen = this.#controller.generation;
      await this.#client.connect(mode);
      if (intent !== this.#intent || !wasStopped) return;
      const state = this.#client.getState();
      if (state.connection === "connected" && state.generation > baseGen && state.mode === mode) {
        this.#pendingRecovery = { intent, generation: state.generation };
        this.#tryFinishRecovery();
      }
    });
  }

  disconnect(): Promise<void> {
    const intent = this.#newIntent();
    this.releaseAll();
    return this.#command(intent, () => this.#client.disconnect());
  }

  /** 从不抛出异常。后端报错或超时一律算无法确认。 */
  emergencyStop(): Promise<StopResult> {
    this.#newIntent();
    if (this.#stopping) return this.#stopping;
    this.#stopRequested = true;
    this.#clearInput();
    // 在途帧可能尚未计入 lastPointer，急停只丢弃未发送的位移。
    this.#hub.setPointer(this.#lastSentPointer);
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
        this.#localStop = moreSevere(this.#localStop, result);
        this.#emit();
        return result;
      });
    // 独立急停之外再发中立快照；即使上次发送相同内容，也不能假定它已送达。
    this.#send(true);
    this.#emit();
    return this.#stopping;
  }

  /** 应用退出时调用。 */
  dispose(): void {
    this.#newIntent();
    this.releaseAll();
    // 等待中立确认时 releaseAll 不发包，停表前再尝试一次。
    if (this.#neutralSeq !== null) this.#retryNeutral();
    this.#unsubscribe();
    this.#endConnection();
    this.#listeners.clear();
  }

  // ---- 内部 ----

  #newIntent(): number {
    this.#pendingRecovery = null;
    return ++this.#intent;
  }

  async #command(intent: number, run: () => Promise<void>): Promise<void> {
    if (intent !== this.#intent) return;
    this.#notice = null;
    try {
      await run();
    } catch {
      if (intent !== this.#intent) return;
      this.#notice = "commandFailed";
    }
    if (intent === this.#intent) this.#emit();
  }

  // 连接完成和首份中立确认可能以任意顺序返回。
  #tryFinishRecovery(): void {
    const rec = this.#pendingRecovery;
    if (!rec || rec.intent !== this.#intent || rec.generation !== this.#generation) return;
    if (this.#neutralSeq !== null || this.#stopping !== null) return;
    this.#stopRequested = false;
    this.#localStop = null;
    this.#pendingRecovery = null;
  }

  /** 准备接受一次新的按下。返回 false 时必须忽略这次输入。 */
  #begin(): boolean {
    if (!this.#ready()) return false;
    this.#notice = null;
    return true;
  }

  #ready(): boolean {
    return (
      this.#generation !== null &&
      !this.#stopRequested &&
      this.#stopping === null &&
      this.#neutralSeq === null
    );
  }

  #onState(): void {
    const state = this.#client.getState();
    if (state.generation < this.#lastGeneration) return;
    this.#controller = state;
    if (state.connection !== "connected") {
      if (this.#generation !== null) this.#endConnection();
    } else if (state.generation > this.#lastGeneration) {
      this.#endConnection();
      this.#lastGeneration = this.#generation = state.generation;
      this.#seq = state.lastSeq;
      this.#acceptedSeq = 0;
      this.#notice = null;
      this.#lastSentPointer = state.lastPointer ?? { x: 0, y: 0 };
      this.#hub.reset(state.device?.capabilities.buttons ?? [], this.#lastSentPointer);
      this.#ticker = setInterval(() => this.#tick(), TICK_MS);
      // 界面重新载入时后端可能还留着旧输入，先用中立状态覆盖。
      this.#requireNeutral();
    }
    this.#emit();
  }

  #clearInput(): void {
    clearTimeout(this.#frame);
    this.#frame = undefined;
    this.#hub.clear();
    this.#lockMode = false;
  }

  #endConnection(): void {
    this.#clearInput();
    this.#pendingRecovery = null;
    this.#generation = null;
    this.#neutralSeq = null;
    this.#inFlight.clear();
    clearInterval(this.#ticker);
  }

  #requireNeutral(): void {
    if (this.#generation === null) return;
    this.#hub.clear();
    this.#lockMode = false;
    this.#neutralSeq = this.#seq + 1;
    this.#send(true);
  }

  #changed(): void {
    if (this.#ready()) this.#send(false);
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
    if (oldest && now - oldest.at >= SUBMIT_TIMEOUT_MS) {
      this.#enterNeutralWait("submitFailed");
      return;
    }
    const heartbeatDue = now - this.#lastSentAt >= HEARTBEAT_MS;
    if (this.#neutralSeq !== null) {
      if (heartbeatDue && this.#inFlight.size === 0) this.#retryNeutral(now);
      return;
    }
    const locksBefore = this.#view.locks.length;
    this.#send(heartbeatDue && !isNeutral(this.#hub.snapshot(now)));
    if (this.#hub.locks(now).length !== locksBefore) this.#emit();
  }

  #retryNeutral(tickAt?: number): void {
    // 等待期间在途包可能推进了基准；按实际消费值重发，不补发丢失的位移。
    const pointer = this.#client.getState().lastPointer ?? this.#lastSentPointer;
    const unsettled = pointer.x !== this.#lastSentPointer.x || pointer.y !== this.#lastSentPointer.y;
    // 往返 200 ms 时，在途帧可能与 100 ms 心跳同刻到达。仅在这个边界多等一轮，销毁时不等。
    if (unsettled && tickAt !== undefined && tickAt - this.#lastSentAt <= HEARTBEAT_MS) return;
    this.#hub.setPointer(pointer);
    this.#send(true);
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
    this.#lastSentPointer = body.pointer;
    this.#inFlight.set(seq, { at: now, neutral: isNeutral(body) });
    (async () => this.#client.submit({ generation, seq, ...body }))().then(
      (result) => this.#onResult(generation, seq, result),
      () => this.#onError(generation, seq),
    );
  }

  #onResult(generation: number, seq: number, result: SubmitResult): void {
    const entry = this.#inFlight.get(seq);
    if (generation !== this.#generation || !entry) return;
    this.#inFlight.delete(seq);
    if (result.status === "accepted") {
      this.#acceptedSeq = Math.max(this.#acceptedSeq, seq);
      if (this.#neutralSeq !== null && entry.neutral && seq >= this.#neutralSeq) {
        this.#neutralSeq = null;
        this.#tryFinishRecovery();
        this.#emit();
      }
      return;
    }
    if (seq <= this.#acceptedSeq) return;
    if (result.reason === "stale") {
      const newerInFlight = [...this.#inFlight.keys()].some((other) => other > seq);
      if (!newerInFlight) this.#enterNeutralWait("submitFailed");
    } else if (result.reason === "busy") {
      this.#enterNeutralWait("busy");
    } else {
      // notConnected 结束这一代；迟到的同代 connected 不能重启它。
      this.#endConnection();
      this.#emit();
    }
  }

  #onError(generation: number, seq: number): void {
    if (generation !== this.#generation || !this.#inFlight.delete(seq)) return;
    if (seq > this.#acceptedSeq) this.#enterNeutralWait("submitFailed");
  }

  /** 作废旧回调，只按心跳重发更高序号的中立快照，避免持续占用时自旋。 */
  #enterNeutralWait(notice: "submitFailed" | "busy"): void {
    this.#clearInput();
    this.#inFlight.clear();
    this.#lastBody = "";
    const state = this.#client.getState();
    this.#seq = Math.max(this.#seq, state.lastSeq);
    this.#hub.setPointer(state.lastPointer ?? this.#lastSentPointer);
    this.#notice = notice;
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
    if (this.#stopRequested) {
      const reported = connection === "stopped" && release?.cause === "emergencyStop" &&
        release.generation === this.#controller.generation;
      return {
        phase: "done",
        cause: "emergencyStop",
        result: reported ? moreSevere(this.#localStop, release.result) : this.#localStop ?? "unconfirmed",
      };
    }
    if (connection === "connecting") return null;
    if (connection !== "connected" && release?.generation === this.#controller.generation) {
      return { phase: "done", cause: release.cause, result: release.result };
    }
    return null;
  }

  #emit(): void {
    this.#view = this.#buildView();
    for (const listener of this.#listeners) listener();
  }
}
