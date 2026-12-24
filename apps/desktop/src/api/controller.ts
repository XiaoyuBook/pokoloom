import type {
  ControlMode,
  ControllerClient,
  ControllerDevice,
  ControllerState,
  HeldInput,
  StickPosition,
  StopResult,
} from "@pokoloom/virtual-gamepad";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { issueMessage } from "../messages";
// 由 Rust 测试从真实连接里取出，见 src-tauri/tests/gamepad.rs。
import reported from "./capabilities.json";
import type { Capabilities, DeviceKind, GamepadView } from "./types";

const KNOWN = reported as Record<"twinjoy" | "easycon", Capabilities>;

export interface DeviceInfo {
  readonly label: string;
  readonly needsPort: boolean;
  readonly name: string;
  readonly detail: string;
  /** 连接前先按这份显示，连接后以设备报告的为准。 */
  readonly capabilities: Capabilities;
}
/** 可以选择的设备。接入新设备时在这里和 Rust 端的 `DeviceKind` 各加一项。 */
export const DEVICES: Record<DeviceKind, DeviceInfo> = {
  twinjoy: {
    label: "TwinJoy 开发板",
    needsPort: true,
    name: "TwinJoy",
    detail: "一对 Joy-Con 2",
    capabilities: KNOWN.twinjoy,
  },
  easycon: {
    label: "伊机控开发板（EasyCon）",
    needsPort: true,
    name: "伊机控",
    detail: "普通手柄",
    capabilities: KNOWN.easycon,
  },
  simulatedTwinjoy: {
    label: "模拟 TwinJoy（不连接硬件）",
    needsPort: false,
    name: "模拟 TwinJoy",
    detail: "按键不会发到任何主机",
    capabilities: KNOWN.twinjoy,
  },
  simulatedEasycon: {
    label: "模拟伊机控（不连接硬件）",
    needsPort: false,
    name: "模拟伊机控",
    detail: "按键不会发到任何主机",
    capabilities: KNOWN.easycon,
  },
};

const KIND_KEY = "pokoloom.gamepad.device";
/** 只记设备类型。端口名每次都要重新选，也不保存。 */
function loadChoice(): DeviceChoice | null {
  try {
    const kind = localStorage.getItem(KIND_KEY);
    return kind !== null && Object.hasOwn(DEVICES, kind) ? { kind: kind as DeviceKind, port: null } : null;
  } catch {
    return null;
  }
}
function saveChoice(choice: DeviceChoice | null): void {
  try {
    if (choice) localStorage.setItem(KIND_KEY, choice.kind);
    else localStorage.removeItem(KIND_KEY);
  } catch {
    // 存不下时只在本次运行中生效。
  }
}

function describeDevice(kind: DeviceKind, capabilities: Capabilities): ControllerDevice {
  const { name, detail, needsPort } = DEVICES[kind];
  const { unsupportedReason, buttons, modes, holdsOnLinkLoss } = capabilities;
  return {
    name,
    detail,
    simulated: !needsPort,
    capabilities: { buttons, modes, holdsOnLinkLoss, ...(unsupportedReason && { unsupportedReason }) },
  };
}

function describeHeld({ buttons, left, right, pointerAsleep }: NonNullable<GamepadView["held"]>): HeldInput {
  const scale = ({ x, y }: StickPosition) => ({ x: x / 1000, y: y / 1000 });
  return { buttons, sticks: { left: scale(left), right: scale(right) }, pointerAsleep };
}

export interface DeviceChoice {
  readonly kind: DeviceKind;
  readonly port: string | null;
}
/** 手柄会话用不到、只有设备面板需要的部分。 */
export interface DeviceState {
  readonly available: boolean;
  readonly choice: DeviceChoice | null;
  /** 设备和串口都选好了，可以连接。 */
  readonly chosen: boolean;
  readonly view: DeviceView | null;
}
/** 不含此刻按着什么，所以变化不频繁。 */
export type DeviceView = Omit<GamepadView, "version" | "held">;

const IDLE = { connection: "disconnected", generation: 0, mode: "gamepad" } as const;
const describe = (code: string): string => {
  const { title, fix } = issueMessage(code);
  return `${title}。${fix}`;
};

/**
 * 输入设备的桌面实现。连接和按键都由 Rust 端负责，这里只转发命令、整理状态。
 * 从不自动连接：选好设备后由用户点「连接」。
 */
export class DeviceController implements ControllerClient {
  readonly #available = isTauri();
  readonly #listeners = new Set<() => void>();
  readonly #heldListeners = new Set<() => void>();
  #version = -1;
  #view: DeviceView | null = null;
  #held: HeldInput | null = null;
  #choice: DeviceChoice | null;
  #broken = false;
  #state: ControllerState;
  #devices: DeviceState;
  /** 取到了第一份状态，或确定取不到。 */
  readonly started: Promise<void>;

  /** `follow`：自己不选设备，只显示主窗口连上的那个，断开后也不变。悬浮窗用。 */
  constructor({ follow = false } = {}) {
    this.#choice = follow ? null : loadChoice();
    this.#state = this.#buildState();
    this.#devices = this.#buildDevices();
    this.started = this.#available ? this.#start() : Promise.resolve();
  }

  readonly getState = (): ControllerState => this.#state;
  readonly getHeld = (): HeldInput | null => this.#held;
  readonly getDevices = (): DeviceState => this.#devices;
  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };
  readonly subscribeHeld = (listener: () => void): (() => void) => {
    this.#heldListeners.add(listener);
    return () => this.#heldListeners.delete(listener);
  };

  /** 只能在没有连接时更换。 */
  select(choice: DeviceChoice | null): void {
    if (this.#isLive()) return;
    this.#choice = choice;
    saveChoice(choice);
    this.#emit();
  }

  /** 只列出端口名，不打开端口。 */
  async ports(): Promise<string[]> {
    const names = await invoke<string[]>("gamepad_ports");
    return names.sort((a, b) => a.localeCompare(b, "en", { numeric: true }));
  }

  /** 唤醒主机、切换握法等。失败时以错误码拒绝。 */
  async host(action: string): Promise<void> {
    await invoke("gamepad_host", { action });
  }

  async connect(mode: ControlMode): Promise<void> {
    if (!this.#choice || !this.#isChosen()) throw new Error("没有选择设备");
    const { kind, port } = this.#choice;
    this.#receive(await invoke<GamepadView>("gamepad_connect", { device: kind, port: port ?? "", mode }));
  }

  async setMode(mode: ControlMode): Promise<void> {
    await invoke("gamepad_set_mode", { mode });
  }

  async disconnect(): Promise<void> {
    await this.#end(false);
  }

  emergencyStop(): Promise<StopResult | null> {
    return this.#end(true);
  }

  /** 先发出、再取结果：发出这一步不等待设备，也不会排在后面的命令之后。 */
  async #end(emergency: boolean): Promise<StopResult | null> {
    await invoke("gamepad_end", { emergency });
    return invoke<StopResult | null>("gamepad_ended");
  }

  async #start(): Promise<void> {
    try {
      // 先订阅再取状态，中间的变化不会漏掉。
      await listen<GamepadView>("gamepad", (event) => this.#receive(event.payload));
      this.#receive(await invoke<GamepadView>("gamepad_state"));
    } catch (error) {
      console.error("手柄通道没有响应", error);
      this.#broken = true;
      this.#emit();
    }
  }

  /** 迟到的旧状态直接丢弃。只是按着的键变了时，不惊动整个界面。 */
  #receive({ version, held, ...view }: GamepadView): void {
    if (version <= this.#version) return;
    this.#version = version;
    this.#held = held && describeHeld(held);
    if (JSON.stringify(view) !== JSON.stringify(this.#view)) {
      this.#view = view;
      this.#emit();
    }
    for (const listener of this.#heldListeners) listener();
  }

  #isLive(): boolean {
    return this.#view?.connection === "connecting" || this.#view?.connection === "connected";
  }

  /** 已选好、可以连接。 */
  #isChosen(): boolean {
    return this.#choice !== null && (this.#choice.port !== null || !DEVICES[this.#choice.kind].needsPort);
  }

  /** 正在说的是哪种设备：有连接时是连着的那个，没有时是选中的那个。 */
  #kind(): DeviceKind | null {
    const used = this.#view?.device ?? null;
    return this.#isLive() ? used : (this.#choice?.kind ?? used);
  }

  #buildState(): ControllerState {
    const view = this.#view;
    const kind = this.#kind();
    const capabilities = (this.#isLive() && view?.capabilities) || (kind && DEVICES[kind].capabilities);
    // 换了设备类型，上一种的状态、结果和错误都不再显示。关窗时的提醒由 Rust 端负责，不受影响。
    const same = view?.device === kind;
    const release = view?.release?.device === kind ? view.release : null;
    const code = (same && view?.error) || null;
    return {
      ...(view ? { connection: view.connection, generation: view.generation, mode: view.mode } : IDLE),
      ...(!same && { connection: "disconnected" }),
      operating: view?.operating ?? false,
      occupied: view?.occupied ?? false,
      device: kind && capabilities && describeDevice(kind, capabilities),
      release,
      error: !this.#available
        ? "浏览器里只能看界面，连接设备需要桌面软件。"
        : this.#broken
          ? "桌面后端没有响应。请重新启动 PokoLoom。"
          : code && describe(code),
    };
  }

  #buildDevices(): DeviceState {
    return { available: this.#available, choice: this.#choice, chosen: this.#isChosen(), view: this.#view };
  }

  #emit(): void {
    this.#state = this.#buildState();
    this.#devices = this.#buildDevices();
    for (const listener of this.#listeners) listener();
  }
}

/** 弹出前端模态框前调用：确认固件松键并持有后端封锁，返回令牌。失败时以错误码拒绝。 */
export async function beginModalRest(): Promise<number | null> {
  if (!isTauri()) return null;
  return invoke<number>("gamepad_begin_modal");
}

/** 前端模态框关闭或卸载后释放后端封锁令牌。 */
export async function endModalRest(id: number): Promise<void> {
  if (isTauri()) await invoke("gamepad_end_modal", { id });
}
