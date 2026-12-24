import {
  CONTROLLER_BUTTONS,
  INPUT_TTL_MS,
  MAX_LOCK_MS,
  type ControllerButton,
  type ControllerClient,
  type ControllerDevice,
  type ControllerState,
  type ControlMode,
  type InputSnapshot,
  type ReleaseReport,
  type StickPosition,
  type StickSide,
  type StopResult,
  type SubmitResult,
} from "./client.ts";

export const MOCK_TWINJOY: ControllerDevice = {
  name: "TwinJoy",
  detail: "一对 Joy-Con 2",
  simulated: true,
  capabilities: { buttons: CONTROLLER_BUTTONS, modes: ["gamepad", "pointer"] },
};

const NOT_ON_PAD: readonly ControllerButton[] = ["c", "leftSl", "leftSr", "rightSl", "rightSr"];

export const MOCK_EASYCON: ControllerDevice = {
  name: "伊机控 EasyCon",
  detail: "普通手柄",
  simulated: true,
  capabilities: {
    buttons: CONTROLLER_BUTTONS.filter((button) => !NOT_ON_PAD.includes(button)),
    modes: ["gamepad"],
    unsupportedReason: "伊机控模拟的是普通手柄，没有这些按键，也没有鼠标模式",
  },
};

export interface MockFaults {
  /** 每次调用的往返延迟，去程与回程各一半。 */
  latencyMs: number;
  /** `lost`：快照没到就报错；`replyLost`：快照已生效但报错；`hang`：永不返回；`busy`：被自动施工占用。 */
  submit: "ok" | "lost" | "replyLost" | "hang" | "busy";
  stop: StopResult | "error" | "hang";
  connect: "ok" | "fail";
}

/** 模拟设备此刻的输出。只用于测试与演示，不代表真实设备的行为。 */
export interface MockOutput {
  readonly buttons: readonly ControllerButton[];
  readonly sticks: Readonly<Record<StickSide, StickPosition>>;
  readonly pointer: { readonly x: number; readonly y: number };
}

const CENTERED = { left: { x: 0, y: 0 }, right: { x: 0, y: 0 } };

/** 按接口约定实现后端一侧的责任：序号与代数校验、续期超时、锁定截止、归中。 */
export class MockControllerClient implements ControllerClient {
  readonly faults: MockFaults = {
    latencyMs: 0,
    submit: "ok",
    stop: "firmwareProcessed",
    connect: "ok",
  };
  /** 收到的全部快照，按到达顺序。 */
  readonly received: InputSnapshot[] = [];
  #listeners = new Set<() => void>();
  #state: ControllerState;
  #input: InputSnapshot | null = null;
  #inputAt = 0;
  #pointerBase = { x: 0, y: 0 };
  #travelled = { x: 0, y: 0 };
  #lockDeadlines = new Map<number, { button: ControllerButton; at: number }>();
  /** 用于让断开、急停之后才完成的连接作废。 */
  #attempt = 0;

  constructor(device: ControllerDevice | null = MOCK_TWINJOY) {
    this.#state = {
      connection: "disconnected",
      generation: 0,
      lastSeq: 0,
      mode: "gamepad",
      device,
      release: null,
      error: null,
    };
  }

  getState(): ControllerState {
    return this.#state;
  }

  subscribe(listener: () => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  async connect(mode: ControlMode): Promise<void> {
    const attempt = ++this.#attempt;
    this.#set({ connection: "connecting", mode, error: null });
    await this.#delay(2);
    if (attempt !== this.#attempt) throw new Error("模拟：连接已取消");
    if (this.faults.connect === "fail" || !this.#state.device) {
      this.#set({ connection: "disconnected", error: "设备没有响应，请检查连接线后重试" });
      throw new Error("模拟：连接失败");
    }
    this.#neutral();
    this.#pointerBase = { x: 0, y: 0 };
    this.#travelled = { x: 0, y: 0 };
    this.#set({
      connection: "connected",
      generation: this.#state.generation + 1,
      lastSeq: 0,
      lastPointer: this.#pointerBase,
      release: null,
    });
  }

  async disconnect(): Promise<void> {
    await this.#delay(1);
    if (this.#state.connection === "disconnected") return;
    this.#end("disconnected", "disconnect", "firmwareProcessed");
  }

  async submit(snapshot: InputSnapshot): Promise<SubmitResult> {
    const { submit } = this.faults;
    await this.#delay(1);
    if (submit === "lost") throw new Error("模拟：快照未送达");
    if (submit === "hang") return new Promise(() => {});
    const result = this.#accept(snapshot, submit === "busy");
    await this.#delay(1);
    if (submit === "replyLost") throw new Error("模拟：回复丢失");
    return result;
  }

  async emergencyStop(): Promise<StopResult> {
    const { stop } = this.faults;
    await this.#delay(1);
    if (stop === "error") throw new Error("模拟：急停调用失败");
    if (stop === "hang") return new Promise(() => {});
    if (this.#state.connection === "connected" || this.#state.connection === "connecting") {
      this.#end("stopped", "emergencyStop", stop);
    }
    await this.#delay(1);
    return this.#state.release?.result ?? "unconfirmed";
  }

  /** 换一个模拟设备。会先断开当前连接。 */
  setDevice(device: ControllerDevice | null): void {
    if (this.#state.connection !== "disconnected") {
      this.#end("disconnected", "disconnect", "firmwareProcessed");
    }
    this.#set({ device, release: null, error: null });
  }

  /** 模拟拔线。 */
  dropLink(): void {
    if (this.#state.connection !== "connected") return;
    this.#end("disconnected", "linkLost", "unconfirmed");
    this.#set({ error: "与设备的连接中断" });
  }

  output(now = performance.now()): MockOutput {
    const input = this.#input;
    if (!input) return { buttons: [], sticks: CENTERED, pointer: { ...this.#travelled } };
    const fresh = now - this.#inputAt < INPUT_TTL_MS;
    const locked = [...this.#lockDeadlines.values()]
      .filter((lock) => now < lock.at)
      .map((lock) => lock.button);
    return {
      buttons: [...new Set([...(fresh ? input.buttons : []), ...locked])].sort(),
      sticks: fresh ? input.sticks : CENTERED,
      pointer: { ...this.#travelled },
    };
  }

  #accept(snapshot: InputSnapshot, busy: boolean): SubmitResult {
    this.received.push(snapshot);
    const { connection, generation, lastSeq } = this.#state;
    if (connection !== "connected" || snapshot.generation !== generation) {
      return { status: "rejected", reason: "notConnected" };
    }
    if (snapshot.seq <= lastSeq) return { status: "rejected", reason: "stale" };

    // 接受与占用都消费序号和累计值；占用时丢弃差值，不能留到下一份快照执行。
    const previous = this.#pointerBase;
    this.#pointerBase = snapshot.pointer;
    this.#state = { ...this.#state, lastSeq: snapshot.seq, lastPointer: this.#pointerBase };
    if (busy) {
      this.#neutral();
      return { status: "rejected", reason: "busy" };
    }
    this.#travelled.x += snapshot.pointer.x - previous.x;
    this.#travelled.y += snapshot.pointer.y - previous.y;
    const now = performance.now();
    const deadlines = new Map<number, { button: ControllerButton; at: number }>();
    for (const { id, button, remainingMs } of snapshot.locks) {
      const at = now + Math.min(remainingMs, MAX_LOCK_MS);
      deadlines.set(id, { button, at: Math.min(at, this.#lockDeadlines.get(id)?.at ?? at) });
    }
    this.#lockDeadlines = deadlines;
    this.#input = snapshot;
    this.#inputAt = now;
    return { status: "accepted" };
  }

  #neutral(): void {
    this.#input = null;
    this.#lockDeadlines.clear();
  }

  #end(
    connection: "disconnected" | "stopped",
    cause: ReleaseReport["cause"],
    result: StopResult,
  ): void {
    this.#attempt++;
    this.#neutral();
    this.#set({ connection, release: { generation: this.#state.generation, cause, result } });
  }

  #set(patch: Partial<ControllerState>): void {
    this.#state = { ...this.#state, ...patch };
    for (const listener of this.#listeners) listener();
  }

  /** 每次调用单独计时，不保证先发先到。 */
  #delay(halves: number): Promise<void> {
    const ms = (this.faults.latencyMs * halves) / 2;
    return ms > 0 ? new Promise((resolve) => setTimeout(resolve, ms)) : Promise.resolve();
  }
}
