import {
  CONTROLLER_BUTTONS,
  INPUT_TTL_MS,
  MAX_LOCK_MS,
  type ControllerButton,
  type ControllerClient,
  type ControllerDevice,
  type ControllerState,
  type ControlMode,
  type InputAttachment,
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
    holdsOnLinkLoss: true,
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

const NOTHING_USED = { seq: 0, lockId: 0, pointer: { x: 0, y: 0 } };
const CENTERED = { left: { x: 0, y: 0 }, right: { x: 0, y: 0 } };

/** 按接口约定实现后端一侧的责任：凭据、序号与代数校验、续期超时、锁定截止、归中。 */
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
  #lockDeadlines = new Map<number, { button: ControllerButton; at: number }>();
  /** 本次连接里已经消费的序号、锁定编号和位移基准。 */
  #resume: Omit<InputAttachment, "id"> = NOTHING_USED;
  #attachments = 0;
  /** 服务端当前唯一有效凭据。换发瞬间即生效，不等待回程到达前端。 */
  #activeAttachment = 0;
  /** 设备实际移动过的总量。 */
  #travelled = { x: 0, y: 0 };
  /** 用于让断开、急停或新连接之后才完成的连接作废。 */
  #attempt = 0;

  constructor(device: ControllerDevice | null = MOCK_TWINJOY) {
    this.#state = {
      connection: "disconnected",
      generation: 0,
      attachment: null,
      operating: false,
      occupied: false,
      locks: [],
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
    this.#resume = NOTHING_USED;
    this.#travelled = { x: 0, y: 0 };
    this.#set({
      connection: "connected",
      generation: this.#state.generation + 1,
      attachment: this.#issueAttachment(),
      operating: false,
      release: null,
    });
  }

  async setMode(mode: ControlMode): Promise<void> {
    const { generation } = this.#state;
    if (this.#state.connection !== "connected") throw new Error("模拟：未连接");
    this.#neutral();
    this.#activeAttachment = 0;
    this.#set({ operating: true, attachment: null });
    await this.#delay(2);
    if (this.#state.connection !== "connected" || this.#state.generation !== generation) {
      throw new Error("模拟：切换模式已取消");
    }
    this.#set({ operating: false, mode, attachment: this.#issueAttachment() });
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

  async reattach(): Promise<void> {
    const { generation } = this.#state;
    await this.#delay(1);
    if (this.#state.connection !== "connected" || this.#state.generation !== generation || this.#state.operating) {
      throw new Error("模拟：当前无法重新接管");
    }
    this.#neutral();
    const attachment = this.#issueAttachment();
    await this.#delay(1);
    if (this.#state.connection !== "connected" || this.#state.generation !== generation || this.#state.operating) {
      throw new Error("模拟：连接已变化");
    }
    if (attachment.id === this.#activeAttachment) this.#set({ attachment });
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

  /** 模拟界面重新载入后接管：清空输入，作废旧凭据。 */
  takeOver(): void {
    if (this.#state.connection !== "connected") return;
    this.#neutral();
    this.#set({ attachment: this.#issueAttachment() });
  }

  /** 模拟一侧手柄与主机断开或重新连上：连接保留，全部输入和锁定松开，界面须重新接管。 */
  changeHost(): void {
    this.takeOver();
  }

  /** 模拟设备自行结束了锁定，例如锁定比界面计时更早到期。 */
  endLocks(): void {
    this.#lockDeadlines.clear();
    this.#set({});
  }

  /** 模拟设备正在执行耗时操作或串口卡写。 */
  setOperating(operating: boolean): void {
    if (this.#state.connection !== "connected") return;
    if (operating) {
      this.#activeAttachment = 0;
      this.#set({ operating: true, attachment: null });
    } else {
      this.#neutral();
      this.#set({ operating: false, attachment: this.#issueAttachment() });
    }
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

  /** 本代后端已消费的续接点，供测试核对。 */
  resumePoint(): Omit<InputAttachment, "id"> {
    return { ...this.#resume, pointer: { ...this.#resume.pointer } };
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
    const { connection, generation, operating } = this.#state;
    if (connection !== "connected" || snapshot.generation !== generation) {
      return { status: "rejected", reason: "notConnected" };
    }
    if (operating) return { status: "rejected", reason: "operating" };
    if (snapshot.attachment !== this.#activeAttachment) return { status: "rejected", reason: "detached" };
    const seen = this.#resume;
    if (snapshot.seq <= seen.seq) return { status: "rejected", reason: "stale", lastSeq: seen.seq };

    // 接受与占用都消费序号、锁定上界和累计值；占用时丢弃差值，不能留到下一份快照执行。
    this.#resume = {
      seq: snapshot.seq,
      lockId: Math.max(seen.lockId, ...snapshot.locks.map((lock) => lock.id)),
      pointer: snapshot.pointer,
    };
    if (busy) {
      this.#neutral();
      this.#state = { ...this.#state, locks: [] };
      return { status: "rejected", reason: "busy" };
    }
    this.#travelled = {
      x: this.#travelled.x + snapshot.pointer.x - seen.pointer.x,
      y: this.#travelled.y + snapshot.pointer.y - seen.pointer.y,
    };
    const now = performance.now();
    const deadlines = new Map<number, { button: ControllerButton; at: number }>();
    for (const { id, button, remainingMs } of snapshot.locks) {
      // 结束过的编号不会再次生效。
      if (id <= seen.lockId && !this.#lockDeadlines.has(id)) continue;
      const at = now + Math.min(remainingMs, MAX_LOCK_MS);
      deadlines.set(id, { button, at: Math.min(at, this.#lockDeadlines.get(id)?.at ?? at) });
    }
    this.#lockDeadlines = deadlines;
    this.#input = snapshot;
    this.#inputAt = now;
    if ([...deadlines.keys()].join() !== this.#state.locks.join()) this.#set({});
    return { status: "accepted" };
  }

  #issueAttachment(): InputAttachment {
    const id = ++this.#attachments;
    this.#activeAttachment = id;
    return { id, ...this.#resume, pointer: { ...this.#resume.pointer } };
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
    this.#activeAttachment = 0;
    this.#neutral();
    const { generation, device } = this.#state;
    const { holdsOnLinkLoss } = device?.capabilities ?? {};
    this.#set({
      connection,
      attachment: null,
      operating: false,
      release: { generation, cause, result, holdsOnLinkLoss },
    });
  }

  #set(patch: Partial<ControllerState>): void {
    const now = performance.now();
    for (const [id, lock] of this.#lockDeadlines) {
      if (now >= lock.at) this.#lockDeadlines.delete(id);
    }
    this.#state = { ...this.#state, locks: [...this.#lockDeadlines.keys()], ...patch };
    for (const listener of this.#listeners) listener();
  }

  /** 每次调用单独计时，不保证先发先到。 */
  #delay(halves: number): Promise<void> {
    const ms = (this.faults.latencyMs * halves) / 2;
    return ms > 0 ? new Promise((resolve) => setTimeout(resolve, ms)) : Promise.resolve();
  }
}
