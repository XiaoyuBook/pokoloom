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

/** 锁定发出后这么久还没在设备上生效，就不再当作锁定。 */
export const LOCK_CONFIRM_MS = 1000;

function moreSevere(a: StopResult | null, b: StopResult | null): StopResult | null {
  if (a === null) return b;
  if (b === null) return a;
  const severity = { firmwareProcessed: 1, hostWritten: 2, unconfirmed: 3 };
  return severity[a] > severity[b] ? a : b;
}

export type SessionNotice = "submitFailed" | "oppositeDirections" | "busy" | "detached" | "lockLost" | "commandFailed";

/** `confirmed`：设备上已经生效。 */
export type LockView = Lock & { readonly confirmed: boolean };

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
  /** 本地输入，不表示设备或游戏已收到。 */
  readonly input: InputBody;
  readonly locks: readonly LockView[];
  readonly lockMode: boolean;
  /** 能否接受新的输入。 */
  readonly ready: boolean;
  /** 已清除本地输入，正在等待控制端接收中立快照。 */
  readonly releasePending: boolean;
  readonly stop: StopView | null;
  readonly notice: SessionNotice | null;
}

/**
 * 把输入合并与 `ControllerClient` 接起来：凭据、编号、续发、失败恢复和急停。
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
  /** 正在使用的凭据；此刻不能输入时为 null。 */
  #attachment: number | null = null;
  /** 后端已作废的凭据，等新的发下来。 */
  #revoked: number | null = null;
  #intent = 0;
  #pendingRecovery: { intent: number; generation: number } | null = null;
  /** 已收到中立快照 `accepted` 的连接代数。 */
  #neutralConfirmedGen: number | null = null;
  #seq = 0;
  #acceptedSeq = 0;
  #inFlight = new Map<number, { at: number; neutral: boolean }>();
  #lastSentPointer = { x: 0, y: 0 };
  #lastBody = "";
  #lastSentAt = 0;
  /** 须被后端接受的中立快照序号。未确认前不接受新输入。 */
  #neutralSeq: number | null = null;
  /** 提交失败或占用后须重新申请凭据，作废旧在途包再发中立。 */
  #needsReattach = false;
  #reattaching: number | null = null;
  /** 急停跨代生效，只有显式重连成功且该代中立已接受才能解除。 */
  #stopRequested = false;
  #stopping: Promise<StopResult | null> | null = null;
  /** 后端没有给出报告时，急停调用自己的结果。 */
  #localStop: Extract<StopView, { phase: "done" }> | null = null;
  #lockMode = false;
  /** 每个锁定发出的时刻；后端确认生效后记为 null。 */
  #lockSentAt = new Map<number, number | null>();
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
    globalThis.document?.addEventListener("visibilitychange", this.#onVisibility);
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
    else if (this.#lockMode) {
      this.#hub.lock(button, this.#lockDurationMs, now);
      const lock = this.#hub.locks(now).find((other) => other.button === button);
      if (lock) this.#lockSentAt.set(lock.id, now);
    } else this.#hub.press(source, button);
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

  /** 保持连接切换模式。先清除本地输入。 */
  setMode(mode: ControlMode): Promise<void> {
    if (!this.#ready() || mode === this.#controller.mode) return Promise.resolve();
    const intent = this.#newIntent();
    this.releaseAll();
    return this.#command(intent, () => this.#client.setMode(mode));
  }

  disconnect(): Promise<void> {
    const intent = this.#newIntent();
    this.releaseAll();
    return this.#command(intent, () => this.#client.disconnect());
  }

  /** 从不抛出异常。后端报错或超时一律算无法确认。 */
  emergencyStop(): Promise<StopResult | null> {
    this.#newIntent();
    if (this.#stopping) return this.#stopping;
    const { device } = this.#controller;
    // 现在就记下：等到时限时连接可能已经没了，而断线后会一直按着的设备要警告得更重。
    const holdsOnLinkLoss = device?.capabilities.holdsOnLinkLoss;
    this.#stopRequested = true;
    this.#clearInput();
    // 急停只丢弃未发送的位移，不回退已发出的位移坐标。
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
        this.#localStop = {
          phase: "done",
          cause: "emergencyStop",
          result: this.#localStop ? moreSevere(this.#localStop.result, result) : result,
          holdsOnLinkLoss: holdsOnLinkLoss ?? this.#localStop?.holdsOnLinkLoss,
        };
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
    this.#clearInput();
    // 等待中立确认时普通发送已暂停，停表前再尝试清空后端输入。
    if (this.#neutralSeq !== null) {
      if (this.#needsReattach) void (async () => this.#client.reattach())().catch(() => {});
      else this.#send(true);
    } else if (this.#ready()) {
      this.#send(false);
    }
    this.#unsubscribe();
    globalThis.document?.removeEventListener("visibilitychange", this.#onVisibility);
    this.#endConnection();
    this.#listeners.clear();
  }

  // ---- 内部 ----

  /** 隐藏后定时器会变慢，须立即告诉后端。 */
  readonly #onVisibility = (): void => {
    if (this.#ready()) this.#send(false);
  };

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

  // 连接完成和首份中立确认可能以任意顺序返回；两者均就绪才解除急停。
  #tryFinishRecovery(): void {
    const rec = this.#pendingRecovery;
    if (!rec || rec.intent !== this.#intent || rec.generation !== this.#generation) return;
    if (
      this.#attachment === null ||
      this.#neutralSeq !== null ||
      this.#neutralConfirmedGen !== rec.generation ||
      this.#stopping !== null
    ) {
      return;
    }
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
      this.#attachment !== null &&
      !this.#stopRequested &&
      this.#stopping === null &&
      this.#neutralSeq === null
    );
  }

  #onState(): void {
    const state = this.#client.getState();
    if (state.generation < this.#lastGeneration) return;
    // 换了设备（且当前未在连接中、急停也已完成），上一台的急停结果和停用状态不再沿用到新设备。
    const changed = state.device?.name !== this.#controller.device?.name;
    if (changed && state.connection === "disconnected" && this.#stopping === null) {
      this.#stopRequested = false;
      this.#localStop = null;
      this.#pendingRecovery = null;
    }
    this.#controller = state;
    if (state.connection !== "connected") {
      if (this.#generation !== null) this.#endConnection();
    } else {
      const newGen = state.generation > this.#lastGeneration;
      if (newGen) {
        this.#endConnection();
        this.#lastGeneration = this.#generation = state.generation;
        this.#seq = 0;
        this.#acceptedSeq = 0;
        this.#neutralConfirmedGen = null;
        this.#revoked = null;
        this.#notice = null;
        this.#lastSentPointer = { x: 0, y: 0 };
        this.#hub.reset(state.device?.capabilities.buttons ?? []);
      }
      const attachment = this.#generation === state.generation ? state.attachment : null;
      if (attachment === null || attachment.id === this.#revoked) {
        if (this.#attachment !== null || this.#reattaching !== null) this.#endInput();
      } else if (attachment.id !== this.#attachment) {
        const sameGen = !newGen;
        this.#endInput();
        if (this.#notice === "detached") this.#notice = null;
        this.#attachment = attachment.id;
        this.#seq = sameGen ? Math.max(this.#seq, attachment.seq) : attachment.seq;
        this.#acceptedSeq = sameGen ? Math.max(this.#acceptedSeq, attachment.seq) : attachment.seq;
        this.#lastSentPointer = { ...attachment.pointer };
        this.#hub.reset(state.device?.capabilities.buttons ?? [], attachment, sameGen);
        this.#ticker = setInterval(() => this.#tick(), TICK_MS);
        // 重新接管或新连接都先得到一次中立确认后才开放输入。
        this.#requireNeutral();
      }
    }
    this.#checkLocks();
    this.#emit();
  }

  /** 锁定以后端为准：生效过又消失的，或迟迟没有生效的，都不再当作锁定。 */
  #checkLocks(): void {
    const now = performance.now();
    const active = new Set(this.#controller.locks);
    const locks = this.#hub.locks(now);
    for (const id of this.#lockSentAt.keys()) {
      if (!locks.some((lock) => lock.id === id)) this.#lockSentAt.delete(id);
    }
    let lost = false;
    for (const { id, button } of locks) {
      const sentAt = this.#lockSentAt.get(id) ?? null;
      if (active.has(id)) this.#lockSentAt.set(id, null);
      else if (sentAt === null || now - sentAt >= LOCK_CONFIRM_MS) {
        this.#hub.unlock(button);
        this.#lockSentAt.delete(id);
        this.#notice = "lockLost";
        lost = true;
      }
    }
    if (lost && this.#ready()) this.#send(false);
  }

  #clearInput(): void {
    clearTimeout(this.#frame);
    this.#frame = undefined;
    this.#hub.clear();
    this.#lockMode = false;
    this.#lockSentAt.clear();
  }

  /** 此刻不能输入：设备操作中、自动施工占用，或凭据作废；连接代数仍保留。 */
  #endInput(): void {
    this.#clearInput();
    this.#attachment = null;
    this.#neutralSeq = null;
    this.#needsReattach = false;
    this.#reattaching = null;
    this.#inFlight.clear();
    this.#lastBody = "";
    clearInterval(this.#ticker);
  }

  #endConnection(): void {
    this.#endInput();
    this.#pendingRecovery = null;
    this.#generation = null;
  }

  #requireNeutral(): void {
    if (this.#generation === null || this.#attachment === null) return;
    this.#clearInput();
    this.#neutralSeq = this.#seq + 1;
    this.#send(true);
  }

  #changed(): void {
    if (this.#ready()) this.#send(false);
    this.#emit();
  }

  /** 摇杆和位移按帧合并；按键变化总是立即提交，避免短按被合并掉。 */
  #changedContinuously(): void {
    if (this.#generation === null || this.#attachment === null) return;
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
    if (this.#reattaching !== null && now - this.#reattaching >= SUBMIT_TIMEOUT_MS) {
      this.#reattaching = null;
      this.#lastSentAt = now;
    }
    const heartbeatDue = now - this.#lastSentAt >= HEARTBEAT_MS;
    if (this.#neutralSeq !== null) {
      if (heartbeatDue && this.#inFlight.size === 0 && this.#reattaching === null) {
        this.#retryNeutral(now);
      }
      return;
    }
    const locksBefore = this.#view.locks.length;
    this.#checkLocks();
    this.#send(heartbeatDue && !isNeutral(this.#hub.snapshot(now)));
    if (this.#hub.locks(now).length !== locksBefore || this.#notice === "lockLost") this.#emit();
  }

  #retryNeutral(now: number): void {
    if (this.#needsReattach) {
      const generation = this.#generation;
      if (generation === null) return;
      this.#reattaching = now;
      this.#lastSentAt = now;
      (async () => this.#client.reattach())().then(
        () => {
          if (this.#generation === generation && this.#reattaching === now) {
            this.#reattaching = null;
          }
        },
        () => {
          if (this.#generation === generation && this.#reattaching === now) {
            this.#reattaching = null;
            this.#lastSentAt = performance.now();
          }
        },
      );
      return;
    }
    this.#send(true);
  }

  #send(force: boolean): void {
    const generation = this.#generation;
    const attachment = this.#attachment;
    if (generation === null || attachment === null) return;
    const now = performance.now();
    const body = this.#hub.snapshot(now);
    const hidden = globalThis.document?.hidden ?? false;
    const key = JSON.stringify([hidden, body.buttons, body.locks.map((lock) => lock.id), body.sticks, body.pointer]);
    if (!force && key === this.#lastBody) return;
    this.#lastBody = key;
    this.#lastSentAt = now;
    const seq = ++this.#seq;
    this.#lastSentPointer = body.pointer;
    this.#inFlight.set(seq, { at: now, neutral: isNeutral(body) });
    (async () => this.#client.submit({ generation, attachment, seq, ...body, hidden }))().then(
      (result) => this.#onResult(generation, attachment, seq, result),
      () => this.#onError(generation, attachment, seq),
    );
  }

  #onResult(generation: number, attachment: number, seq: number, result: SubmitResult): void {
    const entry = this.#inFlight.get(seq);
    if (generation !== this.#generation || attachment !== this.#attachment || !entry) return;
    this.#inFlight.delete(seq);
    if (result.status === "accepted") {
      this.#acceptedSeq = Math.max(this.#acceptedSeq, seq);
      if (this.#neutralSeq !== null && entry.neutral && seq >= this.#neutralSeq) {
        this.#neutralSeq = null;
        this.#neutralConfirmedGen = generation;
        this.#tryFinishRecovery();
        this.#emit();
      }
      return;
    }
    if (result.reason === "detached") {
      this.#revoked = attachment;
      this.#endInput();
      this.#notice = "detached";
      this.#emit();
      return;
    }
    if (result.reason === "notConnected") {
      // notConnected 结束这一代；迟到的同代 connected 不能重启它。
      this.#endConnection();
      this.#emit();
      return;
    }
    if (seq <= this.#acceptedSeq) return;
    if (result.reason === "stale") {
      const newerInFlight = [...this.#inFlight.keys()].some((other) => other > seq);
      if (!newerInFlight) this.#enterNeutralWait("submitFailed", result.lastSeq);
    } else if (result.reason === "oppositeDirections") {
      this.#enterNeutralWait("oppositeDirections");
    } else if (result.reason === "busy") {
      this.#enterNeutralWait("busy");
    } else if (result.reason === "operating") {
      this.#enterNeutralWait(null);
    } else {
      this.#enterNeutralWait("submitFailed");
    }
  }

  #onError(generation: number, attachment: number, seq: number): void {
    if (generation !== this.#generation || attachment !== this.#attachment || !this.#inFlight.delete(seq)) return;
    if (seq > this.#acceptedSeq) this.#enterNeutralWait("submitFailed");
  }

  /** 作废旧回调，按心跳重新申请凭据以作废旧在途包，再发送更高序号的中立快照。 */
  #enterNeutralWait(notice: "submitFailed" | "oppositeDirections" | "busy" | null, lastSeq = 0): void {
    this.#clearInput();
    this.#inFlight.clear();
    this.#lastBody = "";
    this.#seq = Math.max(this.#seq, lastSeq);
    if (notice !== null) this.#notice = notice;
    this.#neutralSeq = this.#seq + 1;
    this.#needsReattach = true;
    this.#lastSentAt = performance.now();
    this.#emit();
  }

  #buildView(): SessionView {
    const now = performance.now();
    return {
      controller: this.#controller,
      input: this.#hub.snapshot(now),
      locks: this.#hub.locks(now).map((lock) => ({
        ...lock,
        confirmed: this.#lockSentAt.get(lock.id) === null,
      })),
      lockMode: this.#lockMode,
      ready: this.#ready(),
      releasePending: this.#neutralSeq !== null,
      stop: this.#stopView(),
      notice: this.#notice,
    };
  }

  #stopView(): StopView | null {
    if (this.#stopping) return { phase: "pending" };
    const { connection, release, device } = this.#controller;
    if (this.#stopRequested) {
      const reported =
        connection === "stopped" &&
        release?.cause === "emergencyStop" &&
        release.generation === this.#controller.generation;
      if (reported) {
        return {
          phase: "done",
          cause: "emergencyStop",
          result: moreSevere(this.#localStop?.result ?? null, release.result),
          holdsOnLinkLoss: release.holdsOnLinkLoss,
        };
      }
      if (this.#localStop !== null) return this.#localStop;
      return {
        phase: "done",
        cause: "emergencyStop",
        result: "unconfirmed",
        holdsOnLinkLoss: device?.capabilities.holdsOnLinkLoss,
      };
    }
    if (connection === "connecting") return null;
    if (connection !== "connected" && release?.generation === this.#controller.generation) {
      const { cause, result, holdsOnLinkLoss } = release;
      return { phase: "done", cause, result, holdsOnLinkLoss };
    }
    return null;
  }

  #emit(): void {
    this.#view = this.#buildView();
    for (const listener of this.#listeners) listener();
  }
}
