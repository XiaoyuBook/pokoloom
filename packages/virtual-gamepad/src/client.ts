/**
 * 虚拟手柄与后端之间的唯一接口。责任划分见 README「前端与 Rust 的责任」。
 */

export const CONTROLLER_BUTTONS = [
  "up", "down", "left", "right",
  "a", "b", "x", "y",
  "l", "r", "zl", "zr",
  "minus", "plus", "home", "capture", "c",
  "ls", "rs",
  "leftSl", "leftSr", "rightSl", "rightSr",
] as const;
export type ControllerButton = (typeof CONTROLLER_BUTTONS)[number];
export type StickSide = "left" | "right";
/** `pointer` 为鼠标模式：设备接受相对位移。 */
export type ControlMode = "gamepad" | "pointer";

/** 归一化坐标，-1 到 1，右、上为正。换算到设备单位由后端负责。 */
export interface StickPosition {
  readonly x: number;
  readonly y: number;
}

export interface DeviceCapabilities {
  readonly buttons: readonly ControllerButton[];
  readonly modes: readonly ControlMode[];
  /** 不支持的按键或模式为什么不能用，直接显示给用户。 */
  readonly unsupportedReason?: string;
}

export interface ControllerDevice {
  /** 设备类型名称，如「TwinJoy」。不得包含地址、串口号或配对信息。 */
  readonly name: string;
  readonly detail: string;
  /** 为 true 时界面始终标注「模拟设备」。 */
  readonly simulated: boolean;
  readonly capabilities: DeviceCapabilities;
}

/**
 * 归中结果，与 `input_port::StopResult` 一一对应：
 * - `firmwareProcessed`：固件已处理松键。不代表游戏已收到。
 * - `hostWritten`：只确认指令已写出。
 * - `unconfirmed`：写入失败、超时或已断线，设备可能仍按着键。
 */
export type StopResult = "firmwareProcessed" | "hostWritten" | "unconfirmed";

export interface ReleaseReport {
  readonly generation: number;
  readonly cause: "emergencyStop" | "disconnect" | "linkLost";
  readonly result: StopResult;
}

/** `stopped`：急停流程已走完，须重新连接才能继续控制。它本身不表示设备已松键。 */
export type ConnectionPhase = "disconnected" | "connecting" | "connected" | "stopped";

export interface ControllerState {
  readonly connection: ConnectionPhase;
  /** 连接代数。每次成功连接都必须递增。 */
  readonly generation: number;
  /** 本代已消费的序号上界（含 busy），新连接为 0。只用于判旧与续号，不是接受或松键确认。 */
  readonly lastSeq: number;
  /** 与 lastSeq 同步的累计位移基准（含 busy），新连接从原点开始。 */
  readonly lastPointer?: { readonly x: number; readonly y: number };
  readonly mode: ControlMode;
  /** 当前选定的设备；没有选定时为 null。 */
  readonly device: ControllerDevice | null;
  /** 最近一次连接结束时的归中结果。 */
  readonly release: ReleaseReport | null;
  /** 连接失败或中断的原因，直接显示给用户。 */
  readonly error: string | null;
}

export interface LockedButton {
  /** 同一次锁定的编号不变。后端对同一编号只能缩短截止时间，不能延长。 */
  readonly id: number;
  readonly button: ControllerButton;
  readonly remainingMs: number;
}

/** 某一时刻的完整输入。后到的快照整体覆盖先前的快照，漏收一份不影响最终状态。 */
export interface InputSnapshot {
  readonly generation: number;
  /** 同一代内严格递增。 */
  readonly seq: number;
  /** 正在按住、但没有锁定的按键。 */
  readonly buttons: readonly ControllerButton[];
  readonly locks: readonly LockedButton[];
  readonly sticks: Readonly<Record<StickSide, StickPosition>>;
  /**
   * 鼠标模式下本代连接以来的累计位移，右、下为正。减去上次消费的基准得到本次位移。
   * busy 只推进基准，不执行位移。
   */
  readonly pointer: { readonly x: number; readonly y: number };
}

/**
 * - `accepted`：快照已成为后端的当前输入。不代表设备或游戏已收到。
 * - notConnected：非当前连接，不改变输出。
 * - stale：同代 seq <= lastSeq，优先于 busy 判定，不归中、不续期、不改变基准。
 * - busy：同代新序号被拒绝，须同步消费序号和位移基准，清空手动输入和锁定。
 */
export type SubmitResult =
  | { readonly status: "accepted" }
  | { readonly status: "rejected"; readonly reason: "stale" | "notConnected" | "busy" };

export interface ControllerClient {
  /** 返回最近一次收到的状态。状态不变时返回同一个对象。 */
  getState(): ControllerState;
  subscribe(listener: () => void): () => void;
  /** 仅本次调用成功建立并发布中立的新代 connected 后才 resolve；失败、取消或被覆盖必须 reject。 */
  connect(mode: ControlMode): Promise<void>;
  /** 松键归中后断开。 */
  disconnect(): Promise<void>;
  /** 抛出异常表示结果不明，前端会清空输入并重复提交中立快照，直到被接受。 */
  submit(snapshot: InputSnapshot): Promise<SubmitResult>;
  /** 不经过普通输入队列，任何时候都可调用，重复调用无副作用。 */
  emergencyStop(): Promise<StopResult>;
}

/** 前端在有输入时重发快照的间隔。 */
export const HEARTBEAT_MS = 100;
/** 后端超过这个时间没收到新快照，就必须松开未锁定的按键并让摇杆归中。 */
export const INPUT_TTL_MS = 500;
/** 任何一次锁定的硬上限，前后端都要执行。 */
export const MAX_LOCK_MS = 10 * 60_000;
