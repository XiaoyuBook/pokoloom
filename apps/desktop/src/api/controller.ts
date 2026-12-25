import type {
  ControlMode,
  ControllerClient,
  ControllerDevice,
  ControllerState,
  InputAttachment,
  InputSnapshot,
  StopResult,
  SubmitResult,
} from "@pokoloom/virtual-gamepad";
import { CONTROLLER_BUTTONS } from "@pokoloom/virtual-gamepad";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { issueMessage } from "../messages";
import type { Attached, DeviceKind, GamepadView } from "./types";

/** 可以选择的设备。接入新设备时在这里和 Rust 端的 `DeviceKind` 各加一项。 */
export const DEVICES: Record<DeviceKind, { label: string; needsPort: boolean; device: ControllerDevice }> = {
  twinjoy: {
    label: "TwinJoy 开发板",
    needsPort: true,
    device: {
      name: "TwinJoy",
      detail: "一对 Joy-Con 2",
      simulated: false,
      // 连接后以设备报告的能力为准。
      capabilities: { buttons: CONTROLLER_BUTTONS, modes: ["gamepad", "pointer"] },
    },
  },
  simulated: {
    label: "模拟设备（不连接硬件）",
    needsPort: false,
    device: {
      name: "模拟 TwinJoy",
      detail: "按键不会发到任何主机",
      simulated: true,
      capabilities: { buttons: CONTROLLER_BUTTONS, modes: ["gamepad", "pointer"] },
    },
  },
};

export interface DeviceChoice {
  readonly kind: DeviceKind;
  readonly port: string | null;
}
/** 手柄会话用不到、只有设备面板需要的部分。 */
export interface DeviceState {
  readonly available: boolean;
  readonly choice: DeviceChoice | null;
  readonly view: GamepadView | null;
}

interface PendingConnect {
  readonly attempt: number;
  readonly baseGen: number;
  readonly mode: ControlMode;
  readonly resolve: () => void;
  readonly reject: (error: Error) => void;
}

const IDLE = { connection: "disconnected", generation: 0, mode: "gamepad" } as const;
const describe = (code: string): string => {
  const { title, fix } = issueMessage(code);
  return `${title}。${fix}`;
};

/**
 * 手动控制通道的桌面实现。连接由 Rust 端持有，这里只转发命令、整理状态。
 * 从不自动连接：选好设备后由用户点「连接」。端口名只留在内存里，不保存。
 */
export class DeviceController implements ControllerClient {
  readonly #available = isTauri();
  readonly #listeners = new Set<() => void>();
  #view: GamepadView | null = null;
  #attachment: (InputAttachment & { epoch: number }) | null = null;
  /** 已经接管过的 `epoch`。被别的界面接走后不抢回来，等下一次变化。 */
  #attachedEpoch: number | null = null;
  /** 见过的最大凭据编号。回复可能乱序，只有编号最大的还有效。 */
  #newest = 0;
  /** 已为哪一代连接重新取过状态。 */
  #refetched = 0;
  #pendingConnect: PendingConnect | null = null;
  #choice: DeviceChoice | null = null;
  #broken = false;
  #state: ControllerState;
  #devices: DeviceState;

  constructor() {
    this.#state = this.#buildState();
    this.#devices = this.#buildDevices();
    if (this.#available) void this.#start();
  }

  readonly getState = (): ControllerState => this.#state;
  readonly getDevices = (): DeviceState => this.#devices;
  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };

  /** 只能在没有连接时更换。 */
  select(choice: DeviceChoice | null): void {
    if (this.#isLive()) return;
    this.#choice = choice;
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

  /** 仅本次调用成功建立并发布新代 `connected` 后才 resolve；失败、取消或被覆盖必须 reject。 */
  async connect(mode: ControlMode): Promise<void> {
    if (!this.#choice || !this.#chosenDevice()) throw new Error("没有选择设备");
    this.#rejectPending("连接已被新的尝试覆盖");
    const { kind, port } = this.#choice;
    const baseGen = this.#view?.generation ?? 0;
    const started = await invoke<GamepadView>("gamepad_connect", {
      device: kind,
      port: port ?? "",
      mode,
    });
    this.#receive(started);
    return new Promise<void>((resolve, reject) => {
      this.#pendingConnect = {
        attempt: started.attempt,
        baseGen,
        mode,
        resolve,
        reject,
      };
      this.#settleConnect();
    });
  }

  async setMode(mode: ControlMode): Promise<void> {
    await invoke("gamepad_set_mode", { mode });
  }

  async disconnect(): Promise<void> {
    await this.#end(false);
  }

  emergencyStop(): Promise<StopResult> {
    return this.#end(true);
  }

  async reattach(): Promise<void> {
    await this.#attach();
  }

  async submit(snapshot: InputSnapshot): Promise<SubmitResult> {
    const result = await invoke<SubmitResult>("gamepad_submit", { snapshot });
    if (result.status === "rejected" && result.reason === "notConnected") this.#refetch(snapshot.generation);
    return result;
  }

  /** 后端说没有连接，这里却还显示已连接：断线的推送丢了或还没到。每次连接只补取一次。 */
  #refetch(generation: number): void {
    const { connection, generation: current } = this.#state;
    if (connection !== "connected" || generation !== current || this.#refetched === current) return;
    this.#refetched = current;
    this.#takeOver();
  }

  /** 先发出、再取结果：发出这一步不等待设备，也不会排在后面的命令之后。 */
  async #end(emergency: boolean): Promise<StopResult> {
    await invoke("gamepad_end", { emergency });
    return invoke<StopResult>("gamepad_ended");
  }

  async #start(): Promise<void> {
    try {
      // 先订阅再取状态，中间的变化不会漏掉。
      await listen<GamepadView>("gamepad", (event) => this.#receive(event.payload));
      await this.#attach();
    } catch (error) {
      console.error("手柄通道没有响应", error);
      this.#broken = true;
      this.#rejectPending("桌面后端没有响应");
      this.#emit();
    }
  }

  async #attach(): Promise<void> {
    const { state, attachment } = await invoke<Attached>("gamepad_attach");
    this.#attachedEpoch = Math.max(this.#attachedEpoch ?? 0, state.epoch);
    if (attachment && attachment.id > this.#newest) {
      this.#newest = attachment.id;
      this.#attachment = attachment;
    }
    if (!this.#receive(state)) this.#sync();
  }

  /** 迟到的旧状态直接丢弃，返回 false。 */
  #receive(view: GamepadView): boolean {
    if (this.#view && view.version <= this.#view.version) return false;
    this.#view = view;
    this.#sync();
    this.#settleConnect();
    return true;
  }

  #settleConnect(): void {
    const pending = this.#pendingConnect;
    const view = this.#view;
    if (!pending || !view) return;
    if (view.attempt > pending.attempt) {
      this.#pendingConnect = null;
      pending.reject(new Error("连接已被新的尝试覆盖"));
      return;
    }
    if (view.attempt < pending.attempt) return;
    if (view.connection === "connected") {
      this.#pendingConnect = null;
      if (view.generation > pending.baseGen && view.mode === pending.mode) pending.resolve();
      else pending.reject(new Error("连接状态与请求不符"));
    } else if (view.connection === "disconnected" || view.connection === "stopped") {
      this.#pendingConnect = null;
      pending.reject(new Error(view.error ?? "连接未完成"));
    }
  }

  #rejectPending(reason: string): void {
    const pending = this.#pendingConnect;
    if (!pending) return;
    this.#pendingConnect = null;
    pending.reject(new Error(reason));
  }

  #sync(): void {
    const view = this.#view;
    if (!view) return;
    const usable = view.connection === "connected" && !view.operating && !view.occupied;
    if (!usable || this.#attachment?.epoch !== view.epoch) this.#attachment = null;
    if (usable && !this.#attachment && this.#attachedEpoch !== view.epoch) {
      this.#attachedEpoch = view.epoch;
      this.#takeOver();
    }
    this.#emit();
  }

  #takeOver(): void {
    this.#attach().catch((error: unknown) => {
      console.error("接管手柄失败", error);
      this.#broken = true;
      this.#rejectPending("接管手柄失败");
      this.#emit();
    });
  }

  #isLive(): boolean {
    return this.#view?.connection === "connecting" || this.#view?.connection === "connected";
  }

  /** 已选好、可以连接的设备。 */
  #chosenDevice(): ControllerDevice | null {
    if (!this.#choice) return null;
    const { needsPort, device } = DEVICES[this.#choice.kind];
    return needsPort && this.#choice.port === null ? null : device;
  }

  #buildState(): ControllerState {
    const view = this.#view;
    let device = this.#chosenDevice();
    if (view?.device && this.#isLive()) {
      const known = DEVICES[view.device].device;
      const { unsupportedReason, ...reported } = view.capabilities ?? {
        ...known.capabilities,
        unsupportedReason: null,
      };
      device = { ...known, capabilities: { ...reported, ...(unsupportedReason && { unsupportedReason }) } };
    }
    const code = view?.error ?? null;
    return {
      ...(view ? { connection: view.connection, generation: view.generation, mode: view.mode } : IDLE),
      attachment: this.#attachment,
      operating: view?.operating ?? false,
      occupied: view?.occupied ?? false,
      locks: view?.locks ?? [],
      device,
      release: view?.release ?? null,
      error: !this.#available
        ? "浏览器里只能看界面，连接设备需要桌面软件。"
        : this.#broken
          ? "桌面后端没有响应。请重新启动 PokoLoom。"
          : code && describe(code),
    };
  }

  #buildDevices(): DeviceState {
    return { available: this.#available, choice: this.#choice, view: this.#view };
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
