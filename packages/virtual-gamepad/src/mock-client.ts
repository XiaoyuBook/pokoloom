import {
  CONTROLLER_BUTTONS,
  type ControllerButton,
  type ControllerClient,
  type ControllerDevice,
  type ControllerState,
  type ControlMode,
  type Grab,
  type HeldInput,
  type PadClient,
  type PadState,
  type ReleaseReport,
  type StopResult,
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
    holdsOnLinkLoss: true,
  },
};

export const NOTHING_HELD: HeldInput = {
  buttons: [],
  sticks: { left: { x: 0, y: 0 }, right: { x: 0, y: 0 } },
  pointerAsleep: false,
};

export interface MockFaults {
  /** 每次调用的往返延迟，去程与回程各一半。 */
  latencyMs: number;
  stop: StopResult | "error" | "hang";
  connect: "ok" | "fail";
  setMode: "ok" | "error";
}

class Store {
  #listeners = new Set<() => void>();
  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };
  emit(): void {
    for (const listener of this.#listeners) listener();
  }
}

/** 按接口约定实现连接、模式和急停。只用于测试与演示，不代表真实设备的行为。 */
export class MockControllerClient implements ControllerClient {
  readonly faults: MockFaults = { latencyMs: 0, stop: "firmwareProcessed", connect: "ok", setMode: "ok" };
  readonly #changes = new Store();
  readonly #inputs = new Store();
  #state: ControllerState;
  #held: HeldInput | null = null;
  /** 用于让断开、急停之后才完成的连接作废。 */
  #attempt = 0;

  constructor(device: ControllerDevice | null = MOCK_TWINJOY) {
    this.#state = {
      connection: "disconnected",
      generation: 0,
      operating: false,
      occupied: false,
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
    return this.#changes.subscribe(listener);
  }
  getHeld(): HeldInput | null {
    return this.#held;
  }
  subscribeHeld(listener: () => void): () => void {
    return this.#inputs.subscribe(listener);
  }

  async connect(mode: ControlMode): Promise<void> {
    const attempt = ++this.#attempt;
    this.set({ connection: "connecting", mode, error: null });
    await this.#delay(2);
    if (attempt !== this.#attempt) return;
    if (this.faults.connect === "fail" || !this.#state.device) {
      this.set({ connection: "disconnected", error: "设备没有响应，请检查连接线后重试" });
      return;
    }
    this.set({ connection: "connected", generation: this.#state.generation + 1, release: null });
    this.hold({});
  }

  async setMode(mode: ControlMode): Promise<void> {
    const { generation } = this.#state;
    if (this.faults.setMode === "error") throw new Error("模拟：切换失败");
    this.hold({});
    this.set({ operating: true });
    await this.#delay(2);
    if (this.#state.connection !== "connected" || this.#state.generation !== generation) return;
    this.set({ operating: false, mode });
  }

  async disconnect(): Promise<void> {
    await this.#delay(1);
    if (this.#state.connection === "disconnected") return;
    this.#end("disconnected", "disconnect", "firmwareProcessed");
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
    this.set({ device, release: null, error: null });
  }

  /** 模拟拔线。 */
  dropLink(): void {
    if (this.#state.connection !== "connected") return;
    this.#end("disconnected", "linkLost", "unconfirmed");
    this.set({ error: "与设备的连接中断" });
  }

  /** 设备现在按着这些，没列出的都松开。 */
  hold(held: Partial<HeldInput>): void {
    this.#held = this.#state.connection === "connected" ? { ...NOTHING_HELD, ...held } : null;
    this.#inputs.emit();
  }

  set(patch: Partial<ControllerState>): void {
    this.#state = { ...this.#state, ...patch };
    this.#changes.emit();
  }

  #end(connection: "disconnected" | "stopped", cause: ReleaseReport["cause"], result: StopResult): void {
    this.#attempt++;
    const { generation, device } = this.#state;
    const { holdsOnLinkLoss } = device?.capabilities ?? {};
    this.set({ connection, operating: false, release: { generation, cause, result, holdsOnLinkLoss } });
    this.hold({});
  }

  #delay(halves: number): Promise<void> {
    const ms = (this.faults.latencyMs * halves) / 2;
    return ms > 0 ? new Promise((resolve) => setTimeout(resolve, ms)) : Promise.resolve();
  }
}

/** 记下悬浮窗要求的每件事，只有 `enter` 会真的改变状态。 */
export class MockPadClient implements PadClient {
  readonly calls: (string | boolean)[][] = [];
  readonly #changes = new Store();
  #state: PadState = {
    open: true,
    grab: "paused",
    notice: null,
    stopping: false,
    moved: { x: 0, y: 0 },
  };

  getState(): PadState {
    return this.#state;
  }
  subscribe(listener: () => void): () => void {
    return this.#changes.subscribe(listener);
  }
  set(patch: Partial<PadState>): void {
    this.#state = { ...this.#state, ...patch };
    this.#changes.emit();
  }
  enter(grab: Grab): void {
    this.calls.push(["enter", grab]);
    this.set({ grab, notice: null });
  }
  drag(start: boolean): void {
    this.calls.push(["drag", start]);
  }
  reset(): void {
    this.calls.push(["reset"]);
  }
  close(): void {
    this.calls.push(["close"]);
  }
  showMain(): void {
    this.calls.push(["showMain"]);
  }
}
